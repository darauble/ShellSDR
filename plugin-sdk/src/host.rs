//! ShellSDR's services to a plugin's service half (spec 47.10): a safe
//! wrapper of the `ssdr_host` table.

use std::ffi::{CStr, CString, c_char};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ffi::ssdr_host;

/// The host table, valid while the plugin is loaded. Call it only from the
/// service's own calls (on ShellSDR's UI thread); [`Waker`] is the one
/// handle for other threads.
#[derive(Clone, Copy)]
pub struct Host {
    raw: *const ssdr_host,
}

/// Wakes ShellSDR from any thread: it asks for the view again.
#[derive(Clone, Copy)]
pub struct Waker {
    raw: *const ssdr_host,
}

// SAFETY: `wake` is callable from any thread (the interface's rule).
unsafe impl Send for Waker {}
unsafe impl Sync for Waker {}

/// Log levels of [`Host::log`] and [`Host::report`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Error = 1,
    Warning = 2,
    Info = 3,
    Debug = 4,
}

/// The type's folders (47.10 `dirs`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Dirs {
    /// The messages folder (the records' day files).
    pub messages: PathBuf,
    pub pictures: PathBuf,
    /// The type's own data (lists, caches).
    pub data: PathBuf,
    /// The type's preferences file (`<config>/plugins/<id>.json`).
    pub config: PathBuf,
}

/// The VFO a frame came from.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VfoInfo {
    pub index: usize,
    pub name: String,
    pub hz: f64,
}

fn c(s: &str) -> CString {
    CString::new(s.replace('\0', " ")).unwrap_or_default()
}

impl Host {
    /// # Safety
    /// `raw` is ShellSDR's host table, valid while the plugin is loaded.
    pub unsafe fn from_raw(raw: *const ssdr_host) -> Self {
        Self { raw }
    }

    fn t(&self) -> &ssdr_host {
        // SAFETY: the table outlives the service (`from_raw`).
        unsafe { &*self.raw }
    }

    /// A handle for the plugin's own threads.
    pub fn waker(&self) -> Waker {
        Waker { raw: self.raw }
    }

    pub fn log(&self, level: LogLevel, text: &str) {
        if let Some(f) = self.t().log {
            // SAFETY: the host's function with a borrowed string.
            unsafe { f(self.t().ctx, level as i32, c(text).as_ptr()) }
        }
    }

    /// A line in the Report's event log.
    pub fn report(&self, level: LogLevel, text: &str) {
        if let Some(f) = self.t().report {
            // SAFETY: as `log`.
            unsafe { f(self.t().ctx, level as i32, c(text).as_ptr()) }
        }
    }

    /// Count `n` of the type's `counter` in the Report.
    pub fn count(&self, counter: &str, n: i64) {
        if let Some(f) = self.t().count {
            // SAFETY: as `log`.
            unsafe { f(self.t().ctx, c(counter).as_ptr(), n) }
        }
    }

    /// A desktop notification.
    pub fn notify(&self, title: &str, body: &str, urgent: bool) {
        if let Some(f) = self.t().notify {
            // SAFETY: as `log`.
            unsafe {
                f(
                    self.t().ctx,
                    c(title).as_ptr(),
                    c(body).as_ptr(),
                    i32::from(urgent),
                )
            }
        }
    }

    pub fn bell(&self) {
        if let Some(f) = self.t().bell {
            // SAFETY: the host's function.
            unsafe { f(self.t().ctx) }
        }
    }

    /// A line to `file` in the messages folder.
    pub fn append_line(&self, file: &str, line: &str) -> Result<(), String> {
        let f = self.t().append_line.ok_or("no append_line")?;
        // SAFETY: as `log`.
        match unsafe { f(self.t().ctx, c(file).as_ptr(), c(line).as_ptr()) } {
            0 => Ok(()),
            _ => Err(format!("cannot write {file}")),
        }
    }

    /// A record for the `records` tabs: ShellSDR writes it to today's day
    /// file (with `v`, `mode` and `utc` first; `utc` is the clock's time
    /// unless the record has one) and lists it.
    pub fn emit_record(&self, record: &Value) -> Result<(), String> {
        let f = self.t().emit_record.ok_or("no emit_record")?;
        let s = c(&record.to_string());
        // SAFETY: as `log`.
        match unsafe { f(self.t().ctx, s.as_ptr()) } {
            0 => Ok(()),
            _ => Err("the record was not written".into()),
        }
    }

    /// The time to stamp records with (UTC s): a recording's own time in
    /// playback.
    pub fn clock(&self) -> f64 {
        // SAFETY: the host's function.
        self.t().clock.map_or(0.0, |f| unsafe { f(self.t().ctx) })
    }

    fn json<T: for<'de> Deserialize<'de>>(&self, p: *mut c_char) -> Option<T> {
        if p.is_null() {
            return None;
        }
        // SAFETY: a NUL-terminated string from the host, freed with its
        // `host_free`.
        let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
        if let Some(free) = self.t().host_free {
            unsafe { free(self.t().ctx, p) };
        }
        serde_json::from_str(&s).ok()
    }

    /// The user's position (lat, lon), if set.
    pub fn location(&self) -> Option<(f64, f64)> {
        let f = self.t().location?;
        // SAFETY: the host's function.
        let v: Value = self.json(unsafe { f(self.t().ctx) })?;
        Some((v.get("lat")?.as_f64()?, v.get("lon")?.as_f64()?))
    }

    /// The type's folders.
    pub fn dirs(&self) -> Dirs {
        let Some(f) = self.t().dirs else {
            return Dirs::default();
        };
        // SAFETY: the host's function.
        self.json(unsafe { f(self.t().ctx) }).unwrap_or_default()
    }
}

/// A picture's pixel format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureFormat {
    Gray8,
    Rgb24,
}

impl PictureFormat {
    fn name(self) -> &'static str {
        match self {
            PictureFormat::Gray8 => "gray8",
            PictureFormat::Rgb24 => "rgb24",
        }
    }
}

impl Host {
    /// Start a picture `width` pixels wide (a new one of the same id
    /// replaces it).
    pub fn picture_begin(
        &self,
        id: &str,
        width: u32,
        format: PictureFormat,
        title: &str,
    ) -> Result<(), String> {
        let f = self.t().picture_begin.ok_or("no pictures")?;
        // SAFETY: as `log`.
        let r = unsafe {
            f(
                self.t().ctx,
                c(id).as_ptr(),
                width,
                c(format.name()).as_ptr(),
                c(title).as_ptr(),
            )
        };
        (r == 0)
            .then_some(())
            .ok_or_else(|| format!("picture {id} refused"))
    }

    /// Whole rows of pixels (a multiple of the row's bytes).
    pub fn picture_rows(&self, id: &str, rows: &[u8]) -> Result<(), String> {
        let f = self.t().picture_rows.ok_or("no pictures")?;
        // SAFETY: as `log`; the rows are borrowed for the call.
        let r = unsafe { f(self.t().ctx, c(id).as_ptr(), rows.as_ptr(), rows.len()) };
        (r == 0)
            .then_some(())
            .ok_or_else(|| format!("picture {id}: rows refused"))
    }

    /// The picture is complete: ShellSDR saves it as PNG.
    pub fn picture_end(&self, id: &str) -> Result<(), String> {
        let f = self.t().picture_end.ok_or("no pictures")?;
        // SAFETY: as `log`.
        let r = unsafe { f(self.t().ctx, c(id).as_ptr()) };
        (r == 0)
            .then_some(())
            .ok_or_else(|| format!("picture {id} not saved"))
    }

    /// The ABI minor of the ShellSDR the plugin runs in.
    pub fn abi_minor(&self) -> u32 {
        self.t().abi_minor
    }

    /// Effects outside a command (ABI 1.1, ShellSDR 0.6.13-b): a scan
    /// retunes from `tick`. ShellSDR carries them out after the call, as a
    /// command's answer.
    pub fn post_effects(&self, effects: &[crate::Effect]) -> Result<(), String> {
        if effects.is_empty() {
            return Ok(());
        }
        // an older host's table ends before the field: never read it there
        if self.t().abi_minor < 1 {
            return Err("this ShellSDR takes no effects outside a command (ABI 1.0)".into());
        }
        let f = self.t().post_effects.ok_or("no post_effects")?;
        let json = serde_json::to_string(effects).map_err(|e| e.to_string())?;
        // SAFETY: as `log`.
        let r = unsafe { f(self.t().ctx, c(&json).as_ptr()) };
        (r == 0).then_some(()).ok_or_else(|| "effects refused".to_string())
    }
}

impl Waker {
    /// Ask ShellSDR for the view again.
    pub fn wake(&self) {
        // SAFETY: the table outlives the service; `wake` is thread safe.
        let t = unsafe { &*self.raw };
        if let Some(f) = t.wake {
            unsafe { f(t.ctx) }
        }
    }
}

impl Host {
    pub fn wake(&self) {
        self.waker().wake()
    }
}
