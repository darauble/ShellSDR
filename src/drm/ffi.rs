//! The C API of the DBL-DRM library (`libdbldrm.so.1`, DBL-DRM's
//! `include/dbldrm.h`), loaded at run time (spec 13.10, 30.1), and a safe
//! [`Decoder`] over it. The structs mirror the C ones; the library's own
//! `sizeof`s are checked when it is loaded, so a library of another layout is
//! "unavailable", never misread.

use std::ffi::{CStr, c_char};
use std::sync::{Arc, OnceLock};

use super::{DrmInfo, DrmService, RxState};

/// The file the library is loaded from.
pub const LIB_FILE: &str = "libdbldrm.so.1";
/// The C API version this build needs (`DBLDRM_API_VERSION`).
pub const API_VERSION: u32 = 1;
/// `DBLDRM_MAX_SERVICES`.
pub const MAX_SERVICES: usize = 4;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RawConfig {
    pub sample_rate: i32,
    pub audio_rate: i32,
    pub mlc_iterations: i32,
    pub acq_with_frames: i32,
    pub acq_without_symbols: i32,
    pub flip_spectrum: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct RawStatus {
    pub io_status: i32,
    pub time_sync_status: i32,
    pub frame_sync_status: i32,
    pub fac_status: i32,
    pub sdc_status: i32,
    pub audio_status: i32,
    pub has_signal: i32,
    pub if_level_db: f64,
    pub snr_db: f64,
    pub wmer_db: f64,
    pub mer_db: f64,
    pub dc_frequency_hz: f64,
    pub sample_offset_hz: f64,
    pub doppler_hz: f64,
    pub delay_ms: f64,
    pub robustness_mode: i32,
    pub spectrum_occupancy: i32,
    pub interleaver_long: i32,
    pub sdc_qam: i32,
    pub msc_qam: i32,
    pub prot_level_a: i32,
    pub prot_level_b: i32,
    pub num_audio_services: i32,
    pub num_data_services: i32,
    pub cur_service: i32,
    pub bitrate_kbps: f64,
    pub audio_codec: i32,
    pub audio_codec_supported: i32,
    pub audio_mode: i32,
    pub audio_sample_rate: i32,
    pub is_stereo: i32,
    pub label: [c_char; 65],
    pub text_message: [c_char; 257],
    pub country_code: [c_char; 8],
    pub language_code: [c_char; 8],
    pub service_id: i32,
    pub service_label: [[c_char; 65]; MAX_SERVICES],
    pub service_is_audio: [i32; MAX_SERVICES],
    pub year: i32,
    pub month: i32,
    pub day: i32,
    pub utc_hour: i32,
    pub utc_minute: i32,
    pub fac_frames: i64,
    pub fac_ok: i64,
    pub sdc_frames: i64,
    pub sdc_ok: i64,
    pub audio_frames: i64,
    pub audio_ok: i64,
    pub failed: i32,
}

impl Default for RawStatus {
    fn default() -> Self {
        // SAFETY: all-zero is a valid value of this plain C struct.
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
pub struct RawDecoder {
    _p: [u8; 0],
}

/// The library's functions.
pub struct DrmLib {
    _lib: libloading::Library,
    version: unsafe extern "C" fn() -> *const c_char,
    config_default: unsafe extern "C" fn(*mut RawConfig),
    new: unsafe extern "C" fn(*const RawConfig) -> *mut RawDecoder,
    free: unsafe extern "C" fn(*mut RawDecoder),
    push: unsafe extern "C" fn(*mut RawDecoder, *const f32, usize) -> usize,
    pending: unsafe extern "C" fn(*mut RawDecoder) -> usize,
    audio_available: unsafe extern "C" fn(*mut RawDecoder) -> usize,
    pull_audio: unsafe extern "C" fn(*mut RawDecoder, *mut f32, usize) -> usize,
    get_status: unsafe extern "C" fn(*mut RawDecoder, *mut RawStatus),
    restart: unsafe extern "C" fn(*mut RawDecoder),
    select_service: unsafe extern "C" fn(*mut RawDecoder, i32),
    constellation: unsafe extern "C" fn(*mut RawDecoder, i32, *mut f32, i32, *mut i32) -> i32,
    codecs: unsafe extern "C" fn(*mut RawDecoder) -> *const c_char,
    error: unsafe extern "C" fn(*mut RawDecoder) -> *const c_char,
    last_error: unsafe extern "C" fn() -> *const c_char,
}

impl DrmLib {
    /// Load the library at `path`.
    pub fn open(path: &std::path::Path) -> Result<Self, String> {
        // SAFETY: ShellSDR's own type library (see `vfo::types::libs`).
        let lib = unsafe { libloading::Library::new(path) }
            .map_err(|e| format!("cannot load {}: {e}", path.display()))?;
        Self::from_library(lib)
    }

    /// Load it from the library folders (spec 13.10).
    pub fn open_default() -> Result<Self, String> {
        Self::from_library(crate::vfo::types::libs::open(LIB_FILE)?)
    }

    fn from_library(lib: libloading::Library) -> Result<Self, String> {
        macro_rules! sym {
            ($name:literal) => {
                // SAFETY: the signatures match dbldrm.h of DBLDRM_API_VERSION 1.
                *unsafe { lib.get(concat!($name, "\0").as_bytes()) }
                    .map_err(|e| format!("{LIB_FILE}: {e}"))?
            };
        }
        let api_version: unsafe extern "C" fn() -> u32 = sym!("dbldrm_api_version");
        let config_size: unsafe extern "C" fn() -> usize = sym!("dbldrm_config_size");
        let status_size: unsafe extern "C" fn() -> usize = sym!("dbldrm_status_size");
        // SAFETY: plain getters without arguments.
        let (v, cs, ss) = unsafe { (api_version(), config_size(), status_size()) };
        if v != API_VERSION
            || cs != std::mem::size_of::<RawConfig>()
            || ss != std::mem::size_of::<RawStatus>()
        {
            return Err(format!(
                "{LIB_FILE} has API {v} (structs {cs}/{ss} bytes), this ShellSDR needs {API_VERSION} ({}/{})",
                std::mem::size_of::<RawConfig>(),
                std::mem::size_of::<RawStatus>()
            ));
        }
        Ok(Self {
            version: sym!("dbldrm_version"),
            config_default: sym!("dbldrm_config_default"),
            new: sym!("dbldrm_new"),
            free: sym!("dbldrm_free"),
            push: sym!("dbldrm_push"),
            pending: sym!("dbldrm_pending"),
            audio_available: sym!("dbldrm_audio_available"),
            pull_audio: sym!("dbldrm_pull_audio"),
            get_status: sym!("dbldrm_get_status"),
            restart: sym!("dbldrm_restart"),
            select_service: sym!("dbldrm_select_service"),
            constellation: sym!("dbldrm_constellation"),
            codecs: sym!("dbldrm_codecs"),
            error: sym!("dbldrm_error"),
            last_error: sym!("dbldrm_last_error"),
            _lib: lib,
        })
    }

    /// "DBL-DRM 1.0.0 (Dream 2.2, faad2 2.11.2)".
    pub fn version(&self) -> String {
        // SAFETY: a static NUL-terminated string.
        unsafe { cstr((self.version)()) }
    }

    /// The library's default configuration.
    pub fn default_config(&self) -> RawConfig {
        let mut c = RawConfig::default();
        // SAFETY: writes one struct of the checked size.
        unsafe { (self.config_default)(&mut c) };
        c
    }
}

impl RawStatus {
    /// The service's audio is stereo: true stereo or parametric stereo
    /// (HE-AAC v2, the usual kind on short wave; the library's `is_stereo`
    /// counts only the first).
    pub fn stereo(&self) -> bool {
        self.is_stereo != 0 || matches!(self.audio_mode, 1 | 2)
    }
}

/// The library of this process, loaded once (or why it is unavailable).
pub fn shared() -> Result<Arc<DrmLib>, String> {
    static LIB: OnceLock<Result<Arc<DrmLib>, String>> = OnceLock::new();
    LIB.get_or_init(|| DrmLib::open_default().map(Arc::new))
        .clone()
}

/// # Safety
/// `p` is null or a NUL-terminated string.
unsafe fn cstr(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: per the contract above.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

fn text(chars: &[c_char]) -> String {
    let bytes: Vec<u8> = chars
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).trim().to_string()
}

/// One running receiver (its own thread inside the library).
pub struct Decoder {
    lib: Arc<DrmLib>,
    raw: *mut RawDecoder,
}

// SAFETY: every dbldrm_* function may be called from any thread (dbldrm.h).
unsafe impl Send for Decoder {}

impl Decoder {
    /// Start a receiver for complex samples at `sample_rate` (24000 or 48000).
    pub fn new(lib: Arc<DrmLib>, sample_rate: i32, mlc_iterations: i32) -> Result<Self, String> {
        let mut cfg = lib.default_config();
        cfg.sample_rate = sample_rate;
        cfg.audio_rate = crate::engine::AUDIO_RATE as i32;
        cfg.mlc_iterations = mlc_iterations;
        // SAFETY: the config outlives the call.
        let raw = unsafe { (lib.new)(&cfg) };
        if raw.is_null() {
            // SAFETY: a thread-local NUL-terminated string.
            return Err(unsafe { cstr((lib.last_error)()) });
        }
        Ok(Self { lib, raw })
    }

    /// Queue complex samples; returns the frames dropped (decoder behind).
    pub fn push(&mut self, iq: &[num_complex::Complex32]) -> usize {
        if iq.is_empty() {
            return 0;
        }
        // SAFETY: Complex32 is two f32 (re, im), `iq.len()` frames.
        unsafe { (self.lib.push)(self.raw, iq.as_ptr().cast(), iq.len()) }
    }

    /// Input frames not yet taken by the decoder.
    pub fn pending(&self) -> usize {
        // SAFETY: a live handle.
        unsafe { (self.lib.pending)(self.raw) }
    }

    /// Decoded stereo frames waiting.
    pub fn audio_available(&self) -> usize {
        // SAFETY: a live handle.
        unsafe { (self.lib.audio_available)(self.raw) }
    }

    /// Take up to `out.len() / 2` stereo frames; returns how many.
    pub fn pull_audio(&mut self, out: &mut [f32]) -> usize {
        // SAFETY: writes at most `out.len() / 2` interleaved frames.
        unsafe { (self.lib.pull_audio)(self.raw, out.as_mut_ptr(), out.len() / 2) }
    }

    /// The raw status snapshot.
    pub fn raw_status(&self) -> RawStatus {
        let mut s = RawStatus::default();
        // SAFETY: writes one struct of the checked size.
        unsafe { (self.lib.get_status)(self.raw, &mut s) };
        s
    }

    /// The status for the UI.
    pub fn info(&self) -> DrmInfo {
        let mut info = DrmInfo::from_raw(&self.raw_status());
        if info.failed.is_some() {
            // SAFETY: valid until the handle is freed; copied at once.
            info.failed = Some(unsafe { cstr((self.lib.error)(self.raw)) });
        }
        // SAFETY: as above.
        info.codecs = unsafe { cstr((self.lib.codecs)(self.raw)) };
        info
    }

    /// Re-acquire from scratch.
    pub fn restart(&mut self) {
        // SAFETY: a live handle.
        unsafe { (self.lib.restart)(self.raw) }
    }

    /// Decode service `i` (0..3) of the multiplex.
    pub fn select_service(&mut self, i: u8) {
        // SAFETY: a live handle; the library range-checks.
        unsafe { (self.lib.select_service)(self.raw, i32::from(i)) }
    }

    /// The MSC constellation (re, im pairs) and its QAM order.
    pub fn constellation(&mut self, max_points: usize) -> (Vec<f32>, u8) {
        let mut pts = vec![0f32; max_points * 2];
        let mut qam = 0i32;
        // SAFETY: writes at most `max_points` pairs.
        let n = unsafe {
            (self.lib.constellation)(self.raw, 2, pts.as_mut_ptr(), max_points as i32, &mut qam)
        };
        pts.truncate(n.max(0) as usize * 2);
        (pts, qam.clamp(0, 255) as u8)
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: freed once; stops the library's thread.
        unsafe { (self.lib.free)(self.raw) }
    }
}

impl DrmInfo {
    /// The UI's view of a raw status.
    pub fn from_raw(r: &RawStatus) -> Self {
        let locked = r.has_signal != 0;
        let fin = |v: f64| (v.is_finite()).then_some(v as f32);
        let services = (0..MAX_SERVICES)
            .filter_map(|i| {
                let label = text(&r.service_label[i]);
                (!label.is_empty()).then(|| DrmService {
                    index: i as u8,
                    label,
                    audio: r.service_is_audio[i] != 0,
                })
            })
            .collect();
        let time = (r.year > 0 && r.month > 0).then(|| {
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02} UTC",
                r.year, r.month, r.day, r.utc_hour, r.utc_minute
            )
        });
        Self {
            sync: [
                RxState::from_raw(r.io_status),
                RxState::from_raw(r.time_sync_status),
                RxState::from_raw(r.frame_sync_status),
                RxState::from_raw(r.fac_status),
                RxState::from_raw(r.sdc_status),
                RxState::from_raw(r.audio_status),
            ],
            locked,
            snr_db: fin(r.snr_db).filter(|_| locked),
            mer_db: fin(r.mer_db).filter(|_| locked),
            doppler_hz: fin(r.doppler_hz).filter(|&d| locked && d >= 0.0),
            delay_ms: fin(r.delay_ms).filter(|_| locked && r.doppler_hz >= 0.0),
            mode: usize::try_from(r.robustness_mode)
                .ok()
                .and_then(|m| ['A', 'B', 'C', 'D', 'E'].get(m).copied()),
            bandwidth_khz: usize::try_from(r.spectrum_occupancy)
                .ok()
                .and_then(|i| [4.5, 5.0, 9.0, 10.0, 18.0, 20.0].get(i).copied()),
            long_interleaving: r.interleaver_long != 0,
            sdc_qam: r.sdc_qam.clamp(0, 255) as u8,
            msc_qam: r.msc_qam.clamp(0, 255) as u8,
            services,
            current: u8::try_from(r.cur_service).ok(),
            label: text(&r.label),
            text: text(&r.text_message),
            country: text(&r.country_code),
            language: text(&r.language_code),
            bitrate_kbps: fin(r.bitrate_kbps).unwrap_or(0.0),
            codec: match r.audio_codec {
                0 => "AAC",
                1 => "Opus",
                3 => "xHE-AAC",
                _ => "",
            }
            .to_string(),
            codec_supported: r.audio_codec_supported != 0,
            stereo: r.stereo(),
            time,
            counts: [
                r.fac_frames,
                r.fac_ok,
                r.sdc_frames,
                r.sdc_ok,
                r.audio_frames,
                r.audio_ok,
            ]
            .map(|v| v.max(0) as u64),
            failed: (r.failed != 0).then(String::new),
            codecs: String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn the_structs_have_the_c_layout() {
        // printed by a C program against dbldrm.h (x86_64 and aarch64 alike)
        assert_eq!(size_of::<RawConfig>(), 24);
        assert_eq!(size_of::<RawStatus>(), 864);
        assert_eq!(offset_of!(RawStatus, label), 164);
        assert_eq!(offset_of!(RawStatus, text_message), 229);
        assert_eq!(offset_of!(RawStatus, service_label), 508);
        assert_eq!(offset_of!(RawStatus, year), 784);
        assert_eq!(offset_of!(RawStatus, fac_frames), 808);
        assert_eq!(offset_of!(RawStatus, failed), 856);
    }

    fn put(dst: &mut [c_char], s: &str) {
        for (d, b) in dst.iter_mut().zip(s.bytes()) {
            *d = b as c_char;
        }
    }

    #[test]
    fn a_raw_status_becomes_the_ui_view() {
        let mut r = RawStatus {
            has_signal: 1,
            fac_status: 3,
            sdc_status: 1,
            snr_db: 12.34,
            robustness_mode: 1,
            spectrum_occupancy: 3,
            interleaver_long: 1,
            msc_qam: 16,
            sdc_qam: 4,
            doppler_hz: -1.0,
            cur_service: 0,
            audio_codec: 3,
            year: 2026,
            month: 11,
            day: 27,
            utc_hour: 6,
            utc_minute: 30,
            fac_frames: 10,
            fac_ok: 9,
            ..Default::default()
        };
        put(&mut r.label, "KTWR  Japanese ");
        put(&mut r.service_label[0], "KTWR  Japanese");
        put(&mut r.service_label[2], "Data");
        r.service_is_audio[0] = 1;
        let i = DrmInfo::from_raw(&r);
        assert_eq!(i.sync[3], RxState::Ok);
        assert_eq!(i.sync[4], RxState::CrcError);
        assert_eq!(i.mode, Some('B'));
        assert_eq!(i.bandwidth_khz, Some(10.0));
        assert_eq!(i.snr_db, Some(12.34));
        assert_eq!(i.doppler_hz, None, "not estimated");
        assert_eq!(i.label, "KTWR  Japanese");
        assert_eq!(i.codec, "xHE-AAC");
        assert_eq!(i.services.len(), 2);
        assert_eq!(i.services[1].index, 2);
        assert!(!i.services[1].audio);
        assert_eq!(i.time.as_deref(), Some("2026-11-27 06:30 UTC"));
        assert_eq!(i.counts[..2], [10, 9]);
        assert_eq!(i.failed, None);
        let none = DrmInfo::from_raw(&RawStatus {
            robustness_mode: -1,
            spectrum_occupancy: -1,
            cur_service: -1,
            ..Default::default()
        });
        assert_eq!(none.mode, None);
        assert_eq!(none.snr_db, None);
        assert_eq!(none.current, None);
        assert_eq!(none.time, None);
    }

    #[test]
    fn a_missing_library_is_a_reason() {
        let dir = std::env::temp_dir().join(format!("shellsdr-nodrm-{}", std::process::id()));
        let err = match DrmLib::open(&dir.join(LIB_FILE)) {
            Err(e) => e,
            Ok(_) => panic!("loaded a library that is not there"),
        };
        assert!(err.contains("cannot load"), "{err}");
    }
}
