//! The `DRM` VFO type (0.4.10, spec 30): Digital Radio Mondiale. The VFO sits
//! on the DRM channel's center; the channel is mixed to DC, brought to 24 kHz
//! and decoded by the DBL-DRM library (`libdbldrm.so.1`, Dream with faad2) on
//! its own thread. The decoded programme plays as the VFO's audio and is its
//! native recording; the receiver's status goes to the UI a few times a
//! second ([`DataItem::DrmStatus`]). A stereo service plays and records in
//! stereo (0.6.12-b, spec 30.9); a mono one is sent as mono.

use num_complex::Complex32;
use serde_json::{Value, json};

use super::{
    Availability, DRM, DataItem, NativeOutput, ProcessorMeters, Schema, Settings, VfoProcessor,
    VfoType,
};
use crate::drm::ffi::{self, Decoder};
use crate::dsp::resampler::Resampler;
use crate::vfo::front::{self, Conditioning, Front, FrontSpec};

/// The rate the channel is decoded at (DBL-DRM takes 24 or 48 kHz; 24 decodes
/// the same for a third less CPU).
pub const DECODE_RATE: f64 = 24_000.0;
/// A DRM channel (spectrum occupancy 3, what broadcasters use).
pub const BANDWIDTH_HZ: f64 = 10_000.0;
/// DRM frequencies are whole kHz (mostly on the 5 kHz raster).
pub const SNAP_HZ: u64 = 1_000;
/// Status to the UI every this many seconds of signal.
const STATUS_SECONDS: f64 = 0.5;
/// Decoded audio held back at most (then the excess is dropped), seconds.
const MAX_BACKLOG_S: f64 = 0.6;
const TARGET_BACKLOG_S: f64 = 0.3;
/// Input queued in the decoder at most before the DSP thread waits for it
/// (holds a file played at Max to the decoder's pace), seconds.
const MAX_PENDING_S: f64 = 2.0;

/// Settings keys.
pub const SERVICE: &str = "service";
pub const PASSES: &str = "passes";

/// The DRM type.
pub struct DrmType;

/// The service chosen (0..3).
pub fn service(settings: &Settings) -> u8 {
    settings
        .get(SERVICE)
        .and_then(Value::as_u64)
        .map_or(0, |v| v.min(3) as u8)
}

/// MSC decoding passes (1..3).
pub fn passes(settings: &Settings) -> i32 {
    settings
        .get(PASSES)
        .and_then(Value::as_i64)
        .map_or(1, |v| v.clamp(1, 3) as i32)
}

impl VfoType for DrmType {
    fn id(&self) -> &'static str {
        DRM
    }

    fn availability(&self) -> Availability {
        match ffi::shared() {
            Ok(_) => Availability::Ok,
            Err(e) => Availability::Unavailable(e),
        }
    }

    fn schema(&self, _: &Settings) -> Schema {
        let mut schema = json!({
            "vfo_type": DRM,
            "fields": [
                {"key": SERVICE, "label": "Service", "kind": "choice", "default": 0, "bookmark": true,
                 "options": [{"value": 0, "label": "1"}, {"value": 1, "label": "2"},
                             {"value": 2, "label": "3"}, {"value": 3, "label": "4"}]},
                {"key": PASSES, "label": "Passes", "kind": "choice", "default": 1,
                 "options": [{"value": 1, "label": "1"}, {"value": 2, "label": "2"},
                             {"value": 3, "label": "3"}]}
            ]
        });
        schema["fields"] =
            front::with_fields(schema["fields"].as_array().cloned().unwrap_or_default());
        serde_json::from_value(schema).expect("drm schema is valid")
    }

    fn normalize(&self, settings: &mut Settings, _: Option<&str>) {
        for (k, v) in self.defaults() {
            settings.entry(k).or_insert(v);
        }
        let s = service(settings);
        settings.insert(SERVICE.into(), json!(s));
        let p = passes(settings);
        settings.insert(PASSES.into(), json!(p));
    }

    fn native_output(&self) -> NativeOutput {
        NativeOutput::Audio
    }

    fn native_channels(&self, _: &Settings) -> u16 {
        // a stereo service is recorded so; a recording never changes its
        // format, so a mono service is written with L = R
        2
    }

    fn dsp_settings(&self, settings: &Settings) -> Settings {
        let mut s = Settings::new();
        s.insert(SERVICE.into(), json!(service(settings)));
        s.insert(PASSES.into(), json!(passes(settings)));
        s.extend(front::keys_of(settings));
        s
    }

    fn native_token(&self) -> &'static str {
        "drm"
    }

    fn min_baseband_rate(&self, _: &Settings) -> f64 {
        DECODE_RATE
    }

    fn bandwidth_hz(&self, _: &Settings) -> f64 {
        BANDWIDTH_HZ
    }

    fn snap_hz(&self, _: &Settings) -> u64 {
        SNAP_HZ
    }

    fn mode_label(&self, _: &Settings) -> String {
        DRM.to_string()
    }

    fn summary(&self, settings: &Settings) -> String {
        format!("DRM service {}", service(settings) + 1)
    }

    fn build_processor(
        &self,
        settings: &Settings,
        source_rate_hz: f64,
        offset_hz: f64,
    ) -> Box<dyn VfoProcessor> {
        let decoder =
            ffi::shared().and_then(|lib| Decoder::new(lib, DECODE_RATE as i32, passes(settings)));
        let mut p = DrmProcessor::new(
            source_rate_hz,
            offset_hz,
            decoder,
            service(settings),
            passes(settings),
        );
        p.channel
            .front
            .set_conditioning(&Conditioning::for_decoder(settings));
        Box::new(p)
    }
}

/// The channel brought to [`DECODE_RATE`]: cut out by the front end (mixed to
/// DC, decimated by twos, the noise blanker when on, 72.11),
/// then resampled (I and Q alike).
pub struct ChannelTo24k {
    front: Front,
    resample: Option<(Resampler, Resampler)>,
    re: Vec<f32>,
    im: Vec<f32>,
}

impl ChannelTo24k {
    pub fn new(source_rate: f64, offset: f64) -> Self {
        let front = Front::new(FrontSpec {
            source_rate_hz: source_rate,
            center_hz: offset,
            rate_hz: DECODE_RATE,
            dial_offset_hz: 0.0,
        });
        let r = front.rate();
        Self {
            resample: ((r - DECODE_RATE).abs() > 0.5).then(|| {
                (
                    Resampler::new(r, DECODE_RATE),
                    Resampler::new(r, DECODE_RATE),
                )
            }),
            front,
            re: Vec::new(),
            im: Vec::new(),
        }
    }

    pub fn process(&mut self, wideband: &[Complex32]) -> Vec<Complex32> {
        let y = self.front.process(wideband);
        let Some((ri, rq)) = &mut self.resample else {
            return y.to_vec();
        };
        self.re.clear();
        self.im.clear();
        self.re.extend(y.iter().map(|z| z.re));
        self.im.extend(y.iter().map(|z| z.im));
        let i = ri.process(&self.re);
        let q = rq.process(&self.im);
        i.into_iter()
            .zip(q)
            .map(|(a, b)| Complex32::new(a, b))
            .collect()
    }
}

/// The DRM DSP: the channel at 24 kHz into the decoder, its audio out paced to
/// the input, its status to the UI.
pub struct DrmProcessor {
    channel: ChannelTo24k,
    decoder: Result<Decoder, String>,
    source_rate: f64,
    service: u8,
    passes: i32,
    last: Vec<Complex32>,
    power: f32,
    /// Fractional audio frames owed to real time.
    debt: f64,
    lr: Vec<f32>,
    /// The service is stereo: the audio goes out as L, R (0.6.12-b).
    stereo: bool,
    /// Seconds of signal since the last status.
    since_status: f64,
    status: Vec<DataItem>,
    error_sent: bool,
}

impl DrmProcessor {
    pub fn new(
        source_rate: f64,
        offset: f64,
        decoder: Result<Decoder, String>,
        service: u8,
        passes: i32,
    ) -> Self {
        let mut decoder = decoder;
        if let Ok(d) = &mut decoder {
            d.select_service(service);
        }
        Self {
            channel: ChannelTo24k::new(source_rate, offset),
            decoder,
            source_rate,
            service,
            passes,
            last: Vec::new(),
            power: 0.0,
            debt: 0.0,
            lr: Vec::new(),
            stereo: false,
            since_status: STATUS_SECONDS,
            status: Vec::new(),
            error_sent: false,
        }
    }

    /// The decoder's status now (None without a decoder).
    pub fn info(&self) -> Option<crate::drm::DrmInfo> {
        self.decoder.as_ref().ok().map(Decoder::info)
    }

    fn audio(&mut self, input_frames: usize) -> Vec<f32> {
        let audio_rate = crate::engine::AUDIO_RATE as f64;
        self.debt += input_frames as f64 * audio_rate / self.source_rate;
        let want = self.debt as usize;
        self.debt -= want as f64;
        let mut out = Vec::with_capacity(2 * want);
        if let Ok(d) = &mut self.decoder {
            self.stereo = d.raw_status().stereo();
            let mut available = d.audio_available();
            if available as f64 > MAX_BACKLOG_S * audio_rate {
                // a backlog is latency: keep only the target
                let drop = available - (TARGET_BACKLOG_S * audio_rate) as usize;
                self.lr.resize(drop * 2, 0.0);
                available -= d.pull_audio(&mut self.lr);
            }
            let take = want.min(available);
            if take > 0 {
                self.lr.resize(take * 2, 0.0);
                let got = d.pull_audio(&mut self.lr);
                put_frames(&self.lr[..got * 2], self.stereo, &mut out);
            }
        }
        out.resize(if self.stereo { 2 * want } else { want }, 0.0);
        out
    }
}

/// Decoded L, R frames out as L, R (stereo) or their mean (mono).
fn put_frames(lr: &[f32], stereo: bool, out: &mut Vec<f32>) {
    if stereo {
        out.extend_from_slice(lr);
    } else {
        out.extend(lr.chunks(2).map(|f| 0.5 * (f[0] + f[1])));
    }
}

impl VfoProcessor for DrmProcessor {
    fn process(&mut self, wideband: &[Complex32]) -> Vec<f32> {
        let y = self.channel.process(wideband);
        if !y.is_empty() {
            self.power = y.iter().map(|z| z.norm_sqr()).sum::<f32>() / y.len() as f32;
        }
        if let Ok(d) = &mut self.decoder {
            d.push(&y);
            // A file at Max: wait for the decoder instead of dropping input.
            let mut waited = 0;
            while d.pending() as f64 > MAX_PENDING_S * DECODE_RATE && waited < 500 {
                std::thread::sleep(std::time::Duration::from_millis(2));
                waited += 2;
            }
        }
        self.last = y;
        self.since_status += wideband.len() as f64 / self.source_rate;
        if self.since_status >= STATUS_SECONDS {
            self.since_status = 0.0;
            match &self.decoder {
                Ok(d) => self.status = vec![DataItem::DrmStatus(Box::new(d.info()))],
                Err(e) if !self.error_sent => {
                    self.error_sent = true;
                    self.status = vec![DataItem::DrmStatus(Box::new(crate::drm::DrmInfo {
                        failed: Some(e.clone()),
                        ..Default::default()
                    }))];
                }
                Err(_) => {}
            }
        }
        self.audio(wideband.len())
    }

    fn stereo(&self) -> bool {
        self.stereo
    }

    fn channel_iq(&self) -> (&[Complex32], f64) {
        (&self.last, DECODE_RATE)
    }

    fn meters(&self) -> ProcessorMeters {
        ProcessorMeters {
            pilot: None,
            level_db: if self.power > 0.0 {
                10.0 * self.power.log10()
            } else {
                -200.0
            },
            agc_gain_db: None,
            decoder: None,
        }
    }

    fn take_data(&mut self) -> Vec<DataItem> {
        std::mem::take(&mut self.status)
    }

    /// Another service and the noise blanker are taken without restarting
    /// the receiver; other changes rebuild it.
    fn update_settings(&mut self, settings: &Settings) -> bool {
        if passes(settings) != self.passes {
            return false;
        }
        self.channel
            .front
            .set_conditioning(&Conditioning::for_decoder(settings));
        let s = service(settings);
        if s != self.service {
            self.service = s;
            if let Ok(d) = &mut self.decoder {
                d.select_service(s);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_fill_in_and_clamp() {
        let mut s = Settings::new();
        s.insert(SERVICE.into(), json!(9));
        s.insert(PASSES.into(), json!(0));
        DrmType.normalize(&mut s, None);
        assert_eq!(s[SERVICE], 3);
        assert_eq!(s[PASSES], 1);
        assert_eq!(DrmType.summary(&s), "DRM service 4");
        let d: Vec<String> = DrmType.dsp_settings(&s).keys().cloned().collect();
        assert_eq!(d, [front::NB, front::NB_LEVEL, PASSES, SERVICE]);
        assert_eq!(DrmType.bandwidth_hz(&s), 10_000.0);
        assert_eq!(DrmType.min_baseband_rate(&s), 24_000.0);
        assert_eq!(DrmType.native_output(), NativeOutput::Audio);
    }

    fn tone(rate: f64, hz: f64, n: usize) -> Vec<Complex32> {
        (0..n)
            .map(|i| {
                let ph = 2.0 * std::f64::consts::PI * hz * i as f64 / rate;
                Complex32::new(ph.cos() as f32, ph.sin() as f32) * 0.1
            })
            .collect()
    }

    #[test]
    fn the_channel_is_mixed_to_dc_at_24_khz() {
        // 2 MHz input, the VFO 300 kHz up, a tone 2 kHz above the VFO
        let rate = 2_000_000.0;
        let mut ch = ChannelTo24k::new(rate, 300_000.0);
        let x = tone(rate, 302_000.0, 400_000);
        let mut y = Vec::new();
        for b in x.chunks(20_000) {
            y.extend(ch.process(b));
        }
        assert!(
            (y.len() as f64 - 0.2 * DECODE_RATE).abs() < 200.0,
            "{}",
            y.len()
        );
        // the tone is at +2 kHz: phase advance per sample
        let tail = &y[y.len() / 2..];
        let f: f64 = tail
            .windows(2)
            .map(|w| (w[1] * w[0].conj()).arg() as f64)
            .sum::<f64>()
            / (tail.len() - 1) as f64
            * DECODE_RATE
            / (2.0 * std::f64::consts::PI);
        assert!((f - 2_000.0).abs() < 5.0, "{f} Hz");
    }

    #[test]
    fn without_the_library_it_is_silent_real_time_and_says_why() {
        let rate = 48_000.0;
        let mut p = DrmProcessor::new(rate, 0.0, Err("libdbldrm.so.1 not found".into()), 0, 1);
        let mut audio = 0;
        for b in tone(rate, 1_000.0, 48_000).chunks(4_800) {
            audio += p.process(b).len();
        }
        assert_eq!(
            audio, 48_000,
            "one second of audio for one second of signal"
        );
        let data = p.take_data();
        let [DataItem::DrmStatus(info)] = data.as_slice() else {
            panic!("a status expected: {data:?}");
        };
        assert_eq!(info.failed.as_deref(), Some("libdbldrm.so.1 not found"));
        assert!(p.take_data().is_empty());
        assert!(!p.stereo(), "no decoder, no stereo");
        for b in tone(rate, 1_000.0, 48_000).chunks(4_800) {
            p.process(b);
        }
        assert!(p.take_data().is_empty(), "the reason is sent once");
        assert!(p.meters().level_db > -30.0);
    }

    #[test]
    fn a_service_change_is_taken_live_a_passes_change_rebuilds() {
        let mut p = DrmProcessor::new(48_000.0, 0.0, Err("none".into()), 0, 1);
        let mut s = Settings::new();
        s.insert(SERVICE.into(), json!(2));
        s.insert(PASSES.into(), json!(1));
        assert!(p.update_settings(&s));
        assert_eq!(p.service, 2);
        s.insert(PASSES.into(), json!(3));
        assert!(!p.update_settings(&s));
    }

    /// A 16-bit stereo IQ WAV: (rate, samples).
    fn read_iq_wav(path: &str) -> (f64, Vec<Complex32>) {
        let d = std::fs::read(path).expect("the recording");
        let u16_at = |i: usize| u16::from_le_bytes([d[i], d[i + 1]]);
        let u32_at = |i: usize| u32::from_le_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]);
        let (mut p, mut rate) = (12, 0);
        while p + 8 <= d.len() {
            let n = u32_at(p + 4) as usize;
            match &d[p..p + 4] {
                b"fmt " => {
                    assert_eq!((u16_at(p + 10), u16_at(p + 22)), (2, 16), "16-bit stereo");
                    rate = u32_at(p + 12);
                }
                b"data" => {
                    let body = &d[p + 8..(p + 8 + n).min(d.len())];
                    let iq = body
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|c| {
                            let v = |i: usize| {
                                f32::from(i16::from_le_bytes([c[i], c[i + 1]])) / 32768.0
                            };
                            Complex32::new(v(0), v(2))
                        })
                        .collect();
                    return (f64::from(rate), iq);
                }
                _ => {}
            }
            p += 8 + n + (n & 1);
        }
        panic!("no data chunk");
    }

    /// A stereo IQ WAV through the processor as the engine runs it:
    /// `SHELLSDR_DRM_WAV=file.wav [SHELLSDR_DRM_SHIFT=Hz] [SHELLSDR_DRM_SECONDS=s]
    /// cargo test --release drm_from_a_recording -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs a recording and libdbldrm.so.1"]
    fn drm_from_a_recording() {
        let path = std::env::var("SHELLSDR_DRM_WAV").expect("SHELLSDR_DRM_WAV");
        let env = |k: &str, d: f64| {
            std::env::var(k)
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(d)
        };
        let shift = env("SHELLSDR_DRM_SHIFT", 0.0);
        let seconds = env("SHELLSDR_DRM_SECONDS", 120.0);
        let (rate, iq) = read_iq_wav(&path);
        let mut s = Settings::new();
        DrmType.normalize(&mut s, None);
        let mut p = DrmType.build_processor(&s, rate, shift);
        let (mut fed, mut audio, mut loud) = (0usize, 0usize, 0usize);
        let (mut stereo, mut last) = (0usize, None);
        let end = iq.len().min((seconds * rate) as usize);
        for x in iq[..end].chunks((rate / 10.0) as usize) {
            let a = p.process(x);
            let ch = if p.stereo() { 2 } else { 1 };
            audio += a.len() / ch;
            stereo += (ch - 1) * a.len() / 2;
            loud += a.iter().filter(|v| v.abs() > 1e-3).count() / ch;
            fed += x.len();
            for d in p.take_data() {
                if let DataItem::DrmStatus(i) = d {
                    last = Some(i);
                }
            }
        }
        let i = last.expect("status");
        println!(
            "{:.0} s: {}  label {:?} codec {} {:.1} kbit/s  SNR {:?}  counts {:?}  audio {:.1} s ({:.1} s stereo), non-silent {:.1} s",
            fed as f64 / rate,
            i.signal_summary(),
            i.label,
            i.codec,
            i.bitrate_kbps,
            i.snr_db,
            i.counts,
            audio as f64 / crate::engine::AUDIO_RATE as f64,
            stereo as f64 / crate::engine::AUDIO_RATE as f64,
            loud as f64 / crate::engine::AUDIO_RATE as f64,
        );
        assert!((audio as f64 - fed as f64 * crate::engine::AUDIO_RATE as f64 / rate).abs() < 2.0);
    }

    #[test]
    fn a_stereo_service_keeps_its_sides_and_a_mono_one_is_mixed() {
        let lr = [0.5, -0.5, 0.2, 0.4];
        let mut out = Vec::new();
        put_frames(&lr, true, &mut out);
        assert_eq!(out, lr);
        out.clear();
        put_frames(&lr, false, &mut out);
        assert_eq!(out, [0.0, 0.3]);
        assert_eq!(DrmType.native_channels(&Settings::new()), 2);
    }
}
