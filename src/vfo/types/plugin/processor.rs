//! A plugin's DSP half as a [`VfoProcessor`] (spec 47.6, 47.7): the plan
//! and the grant, the channels cut out of the band, one `proc_process` call
//! per block with a block per channel (its time and the gap flag), audio
//! and meters. The proc keeps its state across a retune that keeps the
//! grant (the channels move with the oscillators); another grant rebuilds.

use std::ffi::{CString, c_int};

use num_complex::Complex32;
use shellsdr_plugin::Grant;
use shellsdr_plugin::ffi::{
    SSDR_ERROR, SSDR_FRAME_STATUS, SSDR_GAP, ssdr_block, ssdr_frame, ssdr_meters, ssdr_proc,
};

use super::PluginType;
use super::grant::{Extractor, grant};
use crate::vfo::types::{DataItem, DecoderMeter, ProcessorMeters, Settings, VfoProcessor, VfoType};

/// A processor that does nothing (a failed plugin's VFO).
pub struct Silent;

impl VfoProcessor for Silent {
    fn process(&mut self, _: &[Complex32]) -> Vec<f32> {
        Vec::new()
    }
}

/// UTC seconds now.
fn wall_clock() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// The key of the whole band's block (`wideband: true`).
pub const WIDEBAND_KEY: &str = "wideband";

pub struct PluginProcessor {
    ty: &'static PluginType,
    proc: *mut ssdr_proc,
    settings: Settings,
    vfo_hz: f64,
    center_hz: f64,
    rate: f64,
    grant: Grant,
    ex: Vec<Extractor>,
    keys: Vec<CString>,
    wide_key: CString,
    /// UTC of the next block's first sample (NaN: not told, the wall clock).
    t0: f64,
    gap: bool,
    audio: Vec<f32>,
    /// The plugin failed: nothing more is called but `proc_destroy`.
    dead: bool,
    /// Frames taken from the proc so far.
    frames: usize,
    /// Frames for the service, until `take_data`.
    out: Vec<DataItem>,
}

// SAFETY: a proc is used by one thread at a time (the processor's owner,
// the VFO's thread), which the interface allows (47.12).
unsafe impl Send for PluginProcessor {}

fn grant_shape(g: &Grant) -> (bool, bool, Vec<(&str, f64)>) {
    (
        g.wideband,
        g.audio,
        g.channels
            .iter()
            .map(|c| (c.key.as_str(), c.rate_hz))
            .collect(),
    )
}

impl PluginProcessor {
    /// The plan, the grant and the proc for a VFO at `vfo_hz` in IQ at
    /// `rate` centred at `center_hz`.
    pub fn new(
        ty: &'static PluginType,
        settings: &Settings,
        vfo_hz: f64,
        center_hz: f64,
        rate: f64,
    ) -> Result<Self, String> {
        let plan = ty.plan(settings, vfo_hz, center_hz, rate)?;
        let (g, recipes) = grant(&plan, vfo_hz, center_hz, rate);
        for r in &g.refused {
            log::info!(
                "plugin {}: channel {} not granted: {}",
                ty.id(),
                r.key,
                r.reason
            );
        }
        let create = ty.table.proc_create.ok_or("no proc_create")?;
        let s =
            CString::new(serde_json::to_string(settings).unwrap_or_default()).unwrap_or_default();
        let gj = CString::new(serde_json::to_string(&g).unwrap_or_default()).unwrap_or_default();
        // SAFETY: the plugin's function with borrowed strings.
        let proc = unsafe { create(s.as_ptr(), gj.as_ptr()) };
        if proc.is_null() {
            return Err(ty.last_error("proc_create"));
        }
        let keys = recipes
            .iter()
            .map(|r| CString::new(r.key.clone()).unwrap_or_default())
            .collect();
        Ok(Self {
            ty,
            proc,
            settings: settings.clone(),
            vfo_hz,
            center_hz,
            rate,
            ex: recipes
                .into_iter()
                .map(|r| Extractor::new(r, center_hz, rate))
                .collect(),
            keys,
            grant: g,
            wide_key: CString::new(WIDEBAND_KEY).unwrap_or_default(),
            t0: f64::NAN,
            gap: false,
            audio: Vec::new(),
            dead: false,
            frames: 0,
            out: Vec::new(),
        })
    }

    /// Frames taken from the proc so far.
    pub fn frames_seen(&self) -> usize {
        self.frames
    }

    /// What was granted.
    pub fn grant(&self) -> &Grant {
        &self.grant
    }

    fn alive(&mut self) -> bool {
        if !self.dead && self.ty.failure().is_some() {
            self.dead = true;
        }
        !self.dead
    }

    fn fail(&mut self, why: String) {
        self.ty.fail(why);
        self.dead = true;
    }

    /// Take the frames decoded since the last call, for the type's
    /// service and view: data and plot frames all, status frames the
    /// newest only.
    fn take_frames(&mut self) -> usize {
        let (Some(take), Some(free)) = (self.ty.table.proc_take, self.ty.table.free_frames) else {
            return 0;
        };
        let mut frames: *const ssdr_frame = std::ptr::null();
        // SAFETY: the plugin's functions on its own proc; the frames are
        // valid until `free_frames`.
        let n = unsafe { take(self.proc, &mut frames) };
        if n > 0 && !frames.is_null() {
            let all = unsafe { std::slice::from_raw_parts(frames, n) };
            let mut status = None;
            for f in all {
                let data = if f.data.is_null() || f.len == 0 {
                    Vec::new()
                } else {
                    unsafe { std::slice::from_raw_parts(f.data, f.len) }.to_vec()
                };
                let id = if f.id.is_null() {
                    String::new()
                } else {
                    unsafe { std::ffi::CStr::from_ptr(f.id) }
                        .to_string_lossy()
                        .into_owned()
                };
                let item = DataItem::PluginFrame {
                    plugin: self.ty.type_id().to_string(),
                    kind: f.kind,
                    id,
                    data,
                    t: f.t,
                };
                if f.kind == SSDR_FRAME_STATUS {
                    status = Some(item);
                } else {
                    self.out.push(item);
                }
            }
            self.out.extend(status);
        }
        unsafe { free(self.proc) };
        self.frames += n;
        n
    }
}

impl VfoProcessor for PluginProcessor {
    fn process(&mut self, wideband: &[Complex32]) -> Vec<f32> {
        if !self.alive() || wideband.is_empty() {
            return Vec::new();
        }
        let dur = wideband.len() as f64 / self.rate;
        let t0 = if self.t0.is_finite() {
            self.t0
        } else {
            wall_clock() - dur
        };
        let flags = if std::mem::take(&mut self.gap) {
            SSDR_GAP
        } else {
            0
        };
        self.t0 = f64::NAN;
        let mut blocks: Vec<ssdr_block> = Vec::with_capacity(self.ex.len() + 1);
        if self.grant.wideband {
            blocks.push(ssdr_block {
                key: self.wide_key.as_ptr(),
                hz: self.center_hz,
                rate_hz: self.rate,
                iq: wideband.as_ptr(),
                n: wideband.len(),
                t0,
                flags,
            });
        } else {
            for (e, k) in self.ex.iter_mut().zip(&self.keys) {
                e.process(wideband);
                blocks.push(ssdr_block {
                    key: k.as_ptr(),
                    hz: e.hz,
                    rate_hz: e.recipe.rate_hz,
                    iq: e.out.as_ptr(),
                    n: e.out.len(),
                    t0,
                    flags,
                });
            }
        }
        let cap = (dur * 48_000.0 * 2.0) as usize + 4800;
        self.audio.resize(cap, 0.0);
        let Some(f) = self.ty.table.proc_process else {
            return Vec::new();
        };
        // SAFETY: the plugin's function on its own proc; the blocks and
        // the audio buffer are valid for the call.
        let n = unsafe {
            f(
                self.proc,
                blocks.as_ptr(),
                blocks.len(),
                self.audio.as_mut_ptr(),
                cap,
            )
        };
        if n == SSDR_ERROR {
            let why = self.ty.last_error("proc_process");
            self.fail(why);
            return Vec::new();
        }
        self.take_frames();
        if !self.grant.audio {
            return Vec::new();
        }
        self.audio[..n.min(cap)].to_vec()
    }

    fn stereo(&self) -> bool {
        self.grant.audio && self.grant.stereo
    }

    fn channel_iq(&self) -> (&[Complex32], f64) {
        match self.ex.first() {
            Some(e) => (&e.out, e.recipe.rate_hz),
            None => (&[], 0.0),
        }
    }

    fn channel_center_offset(&self) -> f64 {
        self.ex.first().map_or(0.0, |e| e.hz - self.vfo_hz)
    }

    fn meters(&self) -> ProcessorMeters {
        if self.dead || self.ty.failure().is_some() {
            return ProcessorMeters::default();
        }
        let Some(f) = self.ty.table.proc_meters else {
            return ProcessorMeters::default();
        };
        let mut m = ssdr_meters::default();
        // SAFETY: the plugin's function on its own proc.
        unsafe { f(self.proc, &mut m) };
        ProcessorMeters {
            pilot: None,
            level_db: m.level_db,
            agc_gain_db: m.agc_gain_db.is_finite().then_some(m.agc_gain_db),
            decoder: (m.decoder_level >= 0.0).then_some(DecoderMeter {
                level: m.decoder_level.clamp(0.0, 1.0),
                decoding: m.decoding != 0,
            }),
        }
    }

    fn take_data(&mut self) -> Vec<DataItem> {
        std::mem::take(&mut self.out)
    }

    fn finish(&mut self) {
        if !self.alive() {
            return;
        }
        if let Some(f) = self.ty.table.proc_finish {
            // SAFETY: the plugin's function on its own proc.
            unsafe { f(self.proc) };
        }
        self.take_frames();
    }

    fn update_settings(&mut self, settings: &Settings) -> bool {
        if !self.alive() {
            return false;
        }
        let Some(f) = self.ty.table.proc_update else {
            return false;
        };
        let s =
            CString::new(serde_json::to_string(settings).unwrap_or_default()).unwrap_or_default();
        // SAFETY: the plugin's function on its own proc, a borrowed string.
        let r: c_int = unsafe { f(self.proc, s.as_ptr()) };
        if r < 0 {
            let why = self.ty.last_error("proc_update");
            self.fail(why);
            return false;
        }
        if r == 1 {
            self.settings = settings.clone();
        }
        r == 1
    }

    fn retune(&mut self, vfo_hz: f64, center_hz: f64) -> bool {
        if !self.alive() {
            return false;
        }
        let plan = match self.ty.plan(&self.settings, vfo_hz, center_hz, self.rate) {
            Ok(p) => p,
            Err(why) => {
                self.fail(why);
                return false;
            }
        };
        let (g, _) = grant(&plan, vfo_hz, center_hz, self.rate);
        if grant_shape(&g) != grant_shape(&self.grant) {
            return false;
        }
        for (e, c) in self.ex.iter_mut().zip(&g.channels) {
            e.retune(c.hz, center_hz);
        }
        self.vfo_hz = vfo_hz;
        self.center_hz = center_hz;
        self.grant = g;
        true
    }

    fn mark(&mut self, utc: f64, gap: bool) {
        self.t0 = utc;
        self.gap |= gap;
    }
}

impl Drop for PluginProcessor {
    fn drop(&mut self) {
        if let Some(f) = self.ty.table.proc_destroy {
            // SAFETY: the proc is destroyed once, here. Even a failed
            // plugin gets its memory back.
            unsafe { f(self.proc) };
        }
    }
}
