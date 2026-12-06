//! Digital Radio Mondiale (0.4.10, spec 30): the DBL-DRM library's C API
//! (`ffi`, loaded from `libdbldrm.so.1`), the receiver status the view shows
//! ([`DrmInfo`]) and the view's memory of it ([`DrmLog`]). The VFO type is
//! `vfo::types::drm`, the view `ui::drm_view`.

pub mod ffi;

use std::collections::VecDeque;

/// One stage's receive state (Dream's sync lights).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RxState {
    /// Not present (yet).
    #[default]
    None,
    CrcError,
    DataError,
    Ok,
}

impl RxState {
    pub fn from_raw(v: i32) -> Self {
        match v {
            1 => Self::CrcError,
            2 => Self::DataError,
            3 => Self::Ok,
            _ => Self::None,
        }
    }
}

/// The names of the sync lights, in [`DrmInfo::sync`] order.
pub const SYNC_NAMES: [&str; 6] = ["IO", "Time", "Frame", "FAC", "SDC", "Audio"];

/// A service of the multiplex.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DrmService {
    /// Its number in the multiplex (0..3).
    pub index: u8,
    pub label: String,
    /// An audio service (else data).
    pub audio: bool,
}

/// What the DRM receiver knows, a few times a second.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DrmInfo {
    /// IO, time sync, frame sync, FAC, SDC, audio.
    pub sync: [RxState; 6],
    /// Acquired: the FAC decodes.
    pub locked: bool,
    pub snr_db: Option<f32>,
    pub mer_db: Option<f32>,
    pub doppler_hz: Option<f32>,
    pub delay_ms: Option<f32>,
    /// Robustness mode A..E.
    pub mode: Option<char>,
    pub bandwidth_khz: Option<f32>,
    /// 2 s (else 400 ms) interleaving.
    pub long_interleaving: bool,
    pub sdc_qam: u8,
    pub msc_qam: u8,
    pub services: Vec<DrmService>,
    /// The service decoded.
    pub current: Option<u8>,
    pub label: String,
    /// The current text message.
    pub text: String,
    pub country: String,
    pub language: String,
    pub bitrate_kbps: f32,
    /// "AAC", "xHE-AAC", "Opus" or "".
    pub codec: String,
    /// This build can decode the codec (xHE-AAC needs libfdk-aac.so.2).
    pub codec_supported: bool,
    pub stereo: bool,
    /// The broadcast's clock ("2026-11-27 06:30 UTC").
    pub time: Option<String>,
    /// Since the decoder started: FAC frames, FAC ok, SDC, SDC ok, audio, audio ok.
    pub counts: [u64; 6],
    /// The decoder stopped on an error (why).
    pub failed: Option<String>,
    /// The audio codecs the library has.
    pub codecs: String,
}

impl DrmInfo {
    /// The share of audio frames that decoded, 0..1 (None before any).
    pub fn audio_ratio(&self) -> Option<f64> {
        (self.counts[4] > 0).then(|| self.counts[5] as f64 / self.counts[4] as f64)
    }

    /// "B 10 kHz 16-QAM" (what is known).
    pub fn signal_summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(m) = self.mode {
            parts.push(format!("Mode {m}"));
        }
        if let Some(b) = self.bandwidth_khz {
            parts.push(format!("{b} kHz"));
        }
        if self.mode.is_some() {
            parts.push(
                if self.long_interleaving {
                    "long"
                } else {
                    "short"
                }
                .to_string(),
            );
        }
        if self.sdc_qam > 0 {
            parts.push(format!("SDC {}-QAM", self.sdc_qam));
        }
        if self.msc_qam > 0 {
            parts.push(format!("MSC {}-QAM", self.msc_qam));
        }
        parts.join("  ")
    }
}

/// How many text messages the view keeps.
pub const MAX_TEXTS: usize = 50;

/// The view's memory of a DRM VFO: the latest status and the text messages
/// heard, newest last.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DrmLog {
    pub info: Option<DrmInfo>,
    /// The VFO frequency the log is about (another one starts it afresh).
    pub freq_hz: u64,
    /// (seconds since the epoch, service label, text).
    pub texts: VecDeque<(i64, String, String)>,
}

impl DrmLog {
    /// Take a new status of the VFO at `freq_hz` at `now` (seconds since
    /// the epoch): a new text message is kept; another frequency starts the
    /// log afresh.
    pub fn update(&mut self, info: DrmInfo, freq_hz: u64, now: i64) {
        if freq_hz != self.freq_hz {
            self.clear();
            self.freq_hz = freq_hz;
        }
        let text = info.text.trim();
        if !text.is_empty() && self.texts.back().is_none_or(|(_, _, t)| t != text) {
            self.texts
                .push_back((now, info.label.clone(), text.to_string()));
            while self.texts.len() > MAX_TEXTS {
                self.texts.pop_front();
            }
        }
        self.info = Some(info);
    }

    /// Forget everything (another VFO, a retune).
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_are_kept_once_and_bounded() {
        let mut log = DrmLog::default();
        let info = |t: &str| DrmInfo {
            label: "KTWR".into(),
            text: t.into(),
            ..Default::default()
        };
        log.update(info(""), 7, 1);
        log.update(info("Hello"), 7, 2);
        log.update(info("Hello "), 7, 3);
        log.update(info("World"), 7, 4);
        assert_eq!(log.texts.len(), 2);
        assert_eq!(log.texts[0], (2, "KTWR".into(), "Hello".into()));
        for i in 0..100 {
            log.update(info(&format!("t{i}")), 7, 10 + i);
        }
        assert_eq!(log.texts.len(), MAX_TEXTS);
        assert_eq!(log.texts.back().unwrap().2, "t99");
        log.update(info("Other"), 8, 200);
        assert_eq!(log.texts.len(), 1, "another frequency starts afresh");
        log.clear();
        assert!(log.info.is_none() && log.texts.is_empty());
    }

    #[test]
    fn the_summary_and_ratio_say_what_is_known() {
        let mut i = DrmInfo::default();
        assert_eq!(i.signal_summary(), "");
        assert_eq!(i.audio_ratio(), None);
        i.mode = Some('B');
        i.bandwidth_khz = Some(10.0);
        i.long_interleaving = true;
        i.msc_qam = 16;
        i.sdc_qam = 4;
        i.counts = [10, 9, 3, 3, 50, 40];
        assert_eq!(
            i.signal_summary(),
            "Mode B  10 kHz  long  SDC 4-QAM  MSC 16-QAM"
        );
        assert_eq!(i.audio_ratio(), Some(0.8));
    }

    /// With the library built (`tools/dev libdbldrm`): a decoder runs on
    /// noise, finds nothing and stops cleanly.
    #[test]
    fn the_library_decodes_noise_to_nothing_when_present() {
        let Ok(lib) = ffi::shared() else {
            eprintln!("libdbldrm.so.1 not found: skipped");
            return;
        };
        assert!(lib.version().starts_with("DBL-DRM"), "{}", lib.version());
        let mut d = ffi::Decoder::new(lib, 24_000, 1).expect("decoder");
        let mut seed = 1u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5
        };
        for _ in 0..20 {
            let block: Vec<num_complex::Complex32> = (0..2400)
                .map(|_| num_complex::Complex32::new(noise(), noise()))
                .collect();
            d.push(&block);
            while d.pending() > 12_000 {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        let info = d.info();
        assert!(!info.locked);
        assert_eq!(info.failed, None);
        assert_eq!(info.counts[5], 0);
        d.select_service(1);
        d.restart();
        let _ = d.constellation(64);
        let mut out = vec![0f32; 1024];
        let _ = d.pull_audio(&mut out);
    }
}
