//! The ShellSDR plugin SDK (ShellSDR `SPECIFICATION.md` section 47).
//!
//! A ShellSDR plugin is a `cdylib` that describes one VFO type. ShellSDR
//! asks it which channels it wants ([`Plugin::plan`]), cuts them out of the
//! band and decimates them, and calls its DSP half ([`Proc`]) with the
//! channels' samples on the VFO's own thread. This crate turns the plain C
//! interface (`include/shellsdr_plugin.h`, mirrored in [`ffi`]) into safe
//! traits; [`export_plugin!`] writes the C entry points, with a guard that
//! turns a panic into a failure ShellSDR reports instead of a crash.
//!
//! ```ignore
//! struct Tone;
//! impl shellsdr_plugin::Plugin for Tone { /* ... */ }
//! shellsdr_plugin::export_plugin!(Tone);
//! ```
//!
//! Build the plugin with `panic = "unwind"` (the default): with `abort` a
//! panic would stop ShellSDR, so `export_plugin!` refuses to compile.
//!
//! Licence: GPL-3.0-or-later, as ShellSDR.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[doc(hidden)]
pub mod export;
pub mod ffi;
pub mod host;
pub mod view;

pub use host::{Dirs, Host, LogLevel, PictureFormat, VfoInfo, Waker};
pub use view::{
    Banner, Command, Detail, Effect, Marker, Menu, MenuItem, Row, Rows, Tab, TabKind, View,
    Viewport,
};

pub use num_complex::Complex32;
pub use serde_json;

/// A VFO's settings: a JSON object, as the type's schema describes it.
pub type Settings = serde_json::Map<String, Value>;

/// The ABI this SDK builds plugins for.
pub const ABI: (u32, u32) = (ffi::ABI_MAJOR, ffi::ABI_MINOR);

/// What a type records natively.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Native {
    /// 48 kHz audio (a demodulator): the Audio and Mute rows, WAV recording.
    #[default]
    Audio,
    /// Records ShellSDR keeps in day files (47.3).
    Records,
    /// Pictures.
    Picture,
    /// Text.
    Text,
}

/// The type's description: who made it and its settings (47.15 `describe`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Describe {
    /// The name shown with the id ("Tone (a CW receiver)").
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub url: String,
    /// The settings' fields, in ShellSDR's schema form (each one
    /// `{ "key", "label", "kind", "default", ... }`).
    #[serde(default)]
    pub schema: Vec<Value>,
    #[serde(default)]
    pub native: Native,
    /// The `$t` token of a native recording's file name.
    #[serde(default)]
    pub token: String,
    /// Whether its audio is played (default: `native` is audio).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plays_audio: Option<bool>,
    /// Help rows: (keys, what they do).
    #[serde(default)]
    pub help: Vec<(String, String)>,
    /// The records' layout, for a type whose service emits records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub records: Option<RecordLayout>,
    /// The plots its view may show (47.9).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plots: Vec<PlotDecl>,
    /// Its audio may be stereo (ABI 1.1): native recordings are 2-channel
    /// WAVs (L = R while the audio is mono), as WFM's and DRM's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stereo: bool,
}

/// A plot (47.9): ShellSDR draws a spectrum line over a waterfall.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlotDecl {
    pub id: String,
    #[serde(default)]
    pub title: String,
    pub source: PlotSource,
    /// For `plugin`: the x axis's span (its unit's), from 0.
    #[serde(default)]
    pub span: f64,
    /// For `plugin`: the dB range (else it follows the rows).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db: Option<[f32; 2]>,
}

/// Where a plot's rows come from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlotSource {
    /// The first granted channel's spectrum (ShellSDR computes it).
    #[default]
    Channel,
    /// The plugin's audio.
    Audio,
    /// The rows the proc sends ([`Frame::plot`]: dB values).
    Plugin,
}

/// A channel's state for the channels box ([`Frame::channels`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChannelState {
    pub key: String,
    /// Shown in place of the key when given.
    #[serde(default)]
    pub label: String,
    /// The channel's frequency (0: the VFO's).
    #[serde(default)]
    pub hz: f64,
    /// `idle`, `signal`, `data`, or the plugin's word.
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub level_db: f32,
    #[serde(default)]
    pub snr_db: f32,
}

/// How ShellSDR shows a type's records (47.3, 47.8): the list's columns,
/// the detail's fields in order, the fields the Filter menu offers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RecordLayout {
    pub columns: Vec<Column>,
    /// (field, label) of the detail; empty: every field.
    #[serde(default)]
    pub detail: Vec<(String, String)>,
    /// Fields to filter on (each value seen is offered).
    #[serde(default)]
    pub filters: Vec<String>,
}

/// A column of the records list.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Column {
    /// The record's field (`utc` shows the local time).
    pub field: String,
    pub title: String,
    pub width: u16,
    /// Right aligned.
    #[serde(default)]
    pub right: bool,
}

impl Column {
    pub fn new(field: impl Into<String>, title: impl Into<String>, width: u16) -> Self {
        Self {
            field: field.into(),
            title: title.into(),
            width,
            right: false,
        }
    }

    pub fn right(mut self) -> Self {
        self.right = true;
        self
    }
}

impl Describe {
    /// The schema fields' defaults.
    pub fn defaults(&self) -> Settings {
        self.schema
            .iter()
            .filter_map(|f| {
                Some((
                    f.get("key")?.as_str()?.to_string(),
                    f.get("default")?.clone(),
                ))
            })
            .collect()
    }
}

/// What a VFO of the type looks like for given settings (47.15 `facts`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Facts {
    /// The channel bandwidth (the VFO's marker, channel fit).
    pub bandwidth_hz: f64,
    /// The tuning snap (0 = none).
    #[serde(default)]
    pub snap_hz: u64,
    /// A short mode label (`$r`, the status bar).
    pub mode_label: String,
    /// A compact summary for lists ("TONE 500 Hz").
    pub summary: String,
    /// The lowest IQ rate it decodes from (a minimized baseband).
    pub min_baseband_hz: f64,
    /// The native output is always recorded (a decoder's day files).
    #[serde(default)]
    pub native_always_on: bool,
}

/// Where the VFO is when ShellSDR asks for the plan.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Tuning {
    /// The VFO's frequency (absolute Hz).
    pub vfo_hz: f64,
    /// The band's center.
    pub center_hz: f64,
    /// The band's sample rate.
    pub source_rate_hz: f64,
    /// The part of the band channels may lie in, centred on `center_hz`
    /// (90 % of the rate).
    pub band_hz: f64,
}

/// One channel a plugin asks for (47.6).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelWant {
    /// The plugin's own name for it, given back with every block.
    pub key: String,
    /// Its center (absolute Hz).
    pub hz: f64,
    /// The rate wanted.
    pub rate_hz: f64,
    /// The lowest and highest rate accepted.
    pub min_rate_hz: f64,
    pub max_rate_hz: f64,
    /// The signal's width (what must fit in the span).
    pub bandwidth_hz: f64,
    /// Exactly `rate_hz` (a resampler is added).
    #[serde(default)]
    pub exact: bool,
}

impl ChannelWant {
    /// A channel at `hz`, `bandwidth_hz` wide, at any rate from `rate_hz`
    /// to twice it.
    pub fn new(key: impl Into<String>, hz: f64, rate_hz: f64, bandwidth_hz: f64) -> Self {
        Self {
            key: key.into(),
            hz,
            rate_hz,
            min_rate_hz: rate_hz,
            max_rate_hz: rate_hz * 2.0,
            bandwidth_hz,
            exact: false,
        }
    }

    /// Exactly `rate_hz`.
    pub fn exact(mut self) -> Self {
        self.exact = true;
        self.min_rate_hz = self.rate_hz;
        self.max_rate_hz = self.rate_hz;
        self
    }
}

/// The channels a plugin wants (47.6).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    #[serde(default)]
    pub channels: Vec<ChannelWant>,
    /// The whole band at the source rate instead of channels.
    #[serde(default)]
    pub wideband: bool,
    /// The proc returns 48 kHz audio.
    #[serde(default)]
    pub audio: bool,
    /// The audio as interleaved L, R (ABI 1.1, with `audio`); the grant
    /// says whether it was given (an older ShellSDR gives mono).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stereo: bool,
}

/// A channel ShellSDR gives.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GrantedChannel {
    pub key: String,
    /// Its center (absolute Hz) when granted.
    pub hz: f64,
    /// The rate its blocks come at.
    pub rate_hz: f64,
}

/// A channel ShellSDR did not give, and why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Refused {
    pub key: String,
    pub reason: String,
}

/// What ShellSDR gives for a [`Plan`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Grant {
    #[serde(default)]
    pub channels: Vec<GrantedChannel>,
    #[serde(default)]
    pub refused: Vec<Refused>,
    /// The whole band (key `wideband`) at the source rate.
    #[serde(default)]
    pub wideband: bool,
    #[serde(default)]
    pub audio: bool,
    /// The proc's audio is interleaved L, R (ABI 1.1).
    #[serde(default)]
    pub stereo: bool,
    pub vfo_hz: f64,
    pub center_hz: f64,
    pub source_rate_hz: f64,
}

/// One granted channel's samples; all blocks of a call cover the same time.
#[derive(Debug, Clone, Copy)]
pub struct Block<'a> {
    pub key: &'a str,
    /// Its center now (absolute Hz).
    pub hz: f64,
    pub rate_hz: f64,
    /// Complex samples, DC at `hz`.
    pub iq: &'a [Complex32],
    /// UTC seconds of the first sample (a file's own time in playback).
    pub t0: f64,
    /// Samples were lost before this block: resynchronize.
    pub gap: bool,
}

/// A decoder's live state.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DecoderMeter {
    /// Signal energy where the decoder listens, 0..1.
    pub level: f32,
    /// A message is being read.
    pub decoding: bool,
}

/// The proc's meters for the VFO block and the view.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Meters {
    /// Channel power, dBFS.
    pub level_db: f32,
    pub agc_gain_db: Option<f32>,
    pub decoder: Option<DecoderMeter>,
}

/// What a frame carries (47.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameKind {
    /// Bytes for the plugin's own service.
    Data,
    /// A row of dB values for a declared plot.
    Plot,
    /// JSON: the channels' live states.
    Status,
}

/// Something a proc decoded, handed to ShellSDR by [`Proc::take`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub kind: FrameKind,
    /// The plot's id for `Plot`; a free tag otherwise.
    pub id: String,
    pub data: Vec<u8>,
    /// UTC seconds it refers to.
    pub t: f64,
}

impl Frame {
    /// Bytes for the service.
    pub fn data(data: Vec<u8>, t: f64) -> Self {
        Self {
            kind: FrameKind::Data,
            id: String::new(),
            data,
            t,
        }
    }

    /// A plot row.
    pub fn plot(id: impl Into<String>, db: &[f32], t: f64) -> Self {
        Self {
            kind: FrameKind::Plot,
            id: id.into(),
            data: db.iter().flat_map(|x| x.to_ne_bytes()).collect(),
            t,
        }
    }

    /// The channels' states for the channels box.
    pub fn channels(channels: &[ChannelState], t: f64) -> Self {
        Self::status(&serde_json::json!({ "channels": channels }), t)
    }

    /// The channels' states (JSON).
    pub fn status(json: &Value, t: f64) -> Self {
        Self {
            kind: FrameKind::Status,
            id: String::new(),
            data: json.to_string().into_bytes(),
            t,
        }
    }
}

/// A VFO type (the type functions keep no state: they may be called from
/// any thread at any time).
pub trait Plugin: 'static {
    /// The persisted type id ("TONE"): bookmarks, jobs and profiles keep it.
    const ID: &'static str;
    /// The DSP half.
    type Proc: Proc;
    /// The service half ([`NoService`] for a type without one).
    type Service: Service;

    /// Who made it and its settings.
    fn describe() -> Describe;

    /// Apply dependent rules after `changed` (a field key; `None`: a whole
    /// object was set, e.g. from a bookmark) and clamp values into range.
    /// The default fills missing keys from the schema's defaults.
    fn normalize(settings: &mut Settings, _changed: Option<&str>) {
        for (k, v) in Self::describe().defaults() {
            settings.entry(k).or_insert(v);
        }
    }

    /// The VFO's bandwidth, snap and labels for `settings`.
    fn facts(settings: &Settings) -> Facts;

    /// The channels wanted for a VFO at `at`.
    fn plan(settings: &Settings, at: &Tuning) -> Plan;

    /// The DSP half for a VFO, with what ShellSDR granted.
    fn create_proc(settings: &Settings, grant: &Grant) -> Result<Self::Proc, String>;

    /// The service half (one per type, on ShellSDR's UI thread).
    fn create_service(_host: Host) -> Result<Self::Service, String> {
        Err("this type has no service".into())
    }
}

/// The service half: one per type, fed by every VFO of the type, called on
/// ShellSDR's UI thread. Calls must return within a few milliseconds; long
/// work goes to threads of its own, which [`Waker::wake`] ShellSDR.
pub trait Service: 'static {
    /// A frame a proc decoded, with the VFO it came from.
    fn input(&mut self, vfo: &VfoInfo, frame: &Frame);

    /// About once a second.
    fn tick(&mut self) {}

    /// The view (asked while it is on screen; ShellSDR redraws only when it
    /// changed).
    fn view(&mut self, viewport: &Viewport) -> View;

    /// A command; what ShellSDR is to do.
    fn command(&mut self, _cmd: &Command) -> Vec<Effect> {
        Vec::new()
    }
}

/// The service of a type without one (a demodulator).
pub struct NoService;

impl Service for NoService {
    fn input(&mut self, _: &VfoInfo, _: &Frame) {}

    fn view(&mut self, _: &Viewport) -> View {
        View::default()
    }
}

/// The DSP half: one per VFO, called from that VFO's thread.
pub trait Proc: Send + 'static {
    /// One call per block of time: a block per granted channel. Audio (when
    /// the plan asked for it) is pushed onto `audio` at 48 kHz: mono, or
    /// interleaved L, R when the grant says `stereo`.
    fn process(&mut self, blocks: &[Block<'_>], audio: &mut Vec<f32>);

    /// Take changed settings without a rebuild; false: ShellSDR rebuilds.
    fn update(&mut self, _settings: &Settings) -> bool {
        false
    }

    /// The frames decoded since the last call.
    fn take(&mut self) -> Vec<Frame> {
        Vec::new()
    }

    fn meters(&self) -> Meters {
        Meters::default()
    }

    /// End of input: hand out what is held back (then `take` is called).
    fn finish(&mut self) {}
}
