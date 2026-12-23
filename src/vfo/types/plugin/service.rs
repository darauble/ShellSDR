//! A plugin type's service half (0.6.2-b, spec 47.10): one per type, on
//! the UI thread. [`PluginService`] wraps the plugin's `svc_*` functions and
//! gives the plugin ShellSDR's host table; what the plugin asks of ShellSDR
//! through it (Report lines and counts, notifications, the bell, records)
//! is collected in [`HostOut`] for the app to carry out.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;
use shellsdr_plugin::ffi::{ABI_MAJOR, ABI_MINOR, ssdr_frame, ssdr_host, ssdr_svc};
use shellsdr_plugin::{Command, Dirs, Effect, View, Viewport};

use super::PluginType;

/// What the plugin asked of ShellSDR since the last [`PluginService::take_out`].
#[derive(Debug, Default)]
pub struct HostOut {
    /// (level 1 error .. 4 debug, text) for the Report's event log.
    pub events: Vec<(i32, String)>,
    /// (counter, n) of the type's Report counters.
    pub counts: Vec<(String, i64)>,
    /// (title, body, urgent) desktop notifications.
    pub notify: Vec<(String, String, bool)>,
    pub bell: bool,
    /// Records written (the records book reads them back from the file).
    pub records: usize,
    /// Errors writing files.
    pub errors: Vec<String>,
    /// The pictures' steps, in order (0.6.3-b).
    pub pictures: Vec<PicEvent>,
    /// Effects the service posted outside a command (ABI 1.1, 0.6.13-b).
    pub effects: Vec<shellsdr_plugin::Effect>,
}

/// A step of a picture the service makes.
#[derive(Debug, Clone, PartialEq)]
pub enum PicEvent {
    Begin {
        id: String,
        width: u32,
        /// Bytes per pixel: 1 gray, 3 RGB.
        bpp: u8,
        title: String,
    },
    Rows {
        id: String,
        bytes: Vec<u8>,
    },
    End {
        id: String,
    },
}

/// The widest picture taken (pixels).
pub const MAX_PICTURE_WIDTH: u32 = 8192;

/// The host's state behind `ctx`.
struct Ctx {
    id: &'static str,
    mode: String,
    wake: AtomicBool,
    inner: Mutex<Inner>,
}

struct Inner {
    clock: f64,
    location: Option<(f64, f64)>,
    dirs: Dirs,
    /// Seconds east of UTC at `utc` (the day files are local days).
    offset: fn(i64) -> i32,
    out: HostOut,
}

fn system_offset(utc: i64) -> i32 {
    crate::dsc::time::offset_at(&crate::dsc_app::local_tz(), utc)
}

/// The settings a service runs with, set by the app before its calls.
#[derive(Debug, Clone, PartialEq)]
pub struct HostSetup {
    pub dirs: Dirs,
    pub location: Option<(f64, f64)>,
}

/// The type's folders: messages (the type's recordings folder as it is, no
/// subfolder), pictures (the same), its data and its preferences file.
pub fn dirs_for(ty: &PluginType, rec_dir: &Path, config_dir: &Path) -> Dirs {
    let messages = rec_dir.to_path_buf();
    Dirs {
        pictures: messages.clone(),
        messages,
        data: PathBuf::from(crate::app::expand_home("~/ShellSDR/plugins")).join(ty.type_id()),
        config: config_dir
            .join("plugins")
            .join(format!("{}.json", ty.type_id())),
    }
}

/// A plugin type's running service.
pub struct PluginService {
    ty: &'static PluginType,
    svc: *mut ssdr_svc,
    ctx: Box<Ctx>,
    host: Box<ssdr_host>,
    rev: u64,
    view: Option<View>,
    failed: Option<String>,
}

// SAFETY: the service is used from the UI thread only (47.12); the app
// state that holds it moves between threads only as a whole.
unsafe impl Send for PluginService {}

impl PluginService {
    /// Start the type's service; None when the plugin has none, an error
    /// when `svc_create` failed (the plugin is then disabled).
    pub fn start(ty: &'static PluginType, setup: HostSetup) -> Result<Option<Self>, String> {
        Self::start_with(ty, setup, system_offset)
    }

    pub(crate) fn start_with(
        ty: &'static PluginType,
        setup: HostSetup,
        offset: fn(i64) -> i32,
    ) -> Result<Option<Self>, String> {
        if let Some(why) = ty.failure() {
            return Err(why.to_string());
        }
        let Some(create) = ty.table.svc_create else {
            return Ok(None);
        };
        let ctx = Box::new(Ctx {
            id: ty.type_id(),
            mode: ty.type_id().to_lowercase(),
            wake: AtomicBool::new(false),
            inner: Mutex::new(Inner {
                clock: wall_clock(),
                location: setup.location,
                dirs: setup.dirs,
                offset,
                out: HostOut::default(),
            }),
        });
        let host = Box::new(ssdr_host {
            abi_major: ABI_MAJOR,
            abi_minor: ABI_MINOR,
            ctx: &*ctx as *const Ctx as *mut c_void,
            log: Some(h_log),
            report: Some(h_report),
            count: Some(h_count),
            notify: Some(h_notify),
            bell: Some(h_bell),
            wake: Some(h_wake),
            append_line: Some(h_append_line),
            emit_record: Some(h_emit_record),
            clock: Some(h_clock),
            location: Some(h_location),
            dirs: Some(h_dirs),
            host_free: Some(h_free),
            picture_begin: Some(h_picture_begin),
            picture_rows: Some(h_picture_rows),
            picture_end: Some(h_picture_end),
            post_effects: Some(h_post_effects),
        });
        // SAFETY: the plugin's function; the host table and its ctx live in
        // boxes the service keeps until after `svc_destroy`.
        let svc = unsafe { create(&*host) };
        if svc.is_null() {
            let why = ty.last_error("svc_create");
            ty.fail(why.clone());
            return Err(why);
        }
        Ok(Some(Self {
            ty,
            svc,
            ctx,
            host,
            rev: 0,
            view: None,
            failed: None,
        }))
    }

    pub fn plugin(&self) -> &'static PluginType {
        self.ty
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.ctx.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The failure that stopped the service (the plugin is disabled).
    pub fn failure(&self) -> Option<&str> {
        self.failed.as_deref().or(self.ty.failure())
    }

    fn alive(&mut self) -> bool {
        if self.failed.is_none()
            && let Some(f) = self.ty.failure()
        {
            self.failed = Some(f.to_string());
        }
        self.failed.is_none()
    }

    /// The clock as set.
    pub fn clock(&self) -> f64 {
        self.inner().clock
    }

    /// The time records are stamped with (the recording's in playback).
    pub fn set_clock(&mut self, t: f64) {
        self.inner().clock = t;
    }

    pub fn set_setup(&mut self, setup: &HostSetup) {
        let mut i = self.inner();
        i.location = setup.location;
        i.dirs = setup.dirs.clone();
    }

    pub fn dirs(&self) -> Dirs {
        self.inner().dirs.clone()
    }

    /// Whether the plugin woke ShellSDR (its view changed) since the last
    /// call.
    pub fn take_wake(&mut self) -> bool {
        self.ctx.wake.swap(false, Ordering::Relaxed)
    }

    /// What the plugin asked of ShellSDR.
    pub fn take_out(&mut self) -> HostOut {
        std::mem::take(&mut self.inner().out)
    }

    /// A frame from a VFO's proc.
    pub fn input(
        &mut self,
        vfo: &shellsdr_plugin::VfoInfo,
        kind: u32,
        id: &str,
        data: &[u8],
        t: f64,
    ) {
        if !self.alive() {
            return;
        }
        let Some(f) = self.ty.table.svc_input else {
            return;
        };
        let vfo = CString::new(serde_json::to_string(vfo).unwrap_or_default()).unwrap_or_default();
        let id = CString::new(id).unwrap_or_default();
        let frame = ssdr_frame {
            kind,
            id: id.as_ptr(),
            data: data.as_ptr(),
            len: data.len(),
            t,
        };
        // SAFETY: the plugin's function on its own service; the strings and
        // the frame are borrowed for the call.
        unsafe { f(self.svc, vfo.as_ptr(), &frame) };
        self.check("svc_input");
    }

    /// After a call without a result: a caught panic leaves its message in
    /// `last_error` and disables the plugin.
    fn check(&mut self, what: &str) {
        if self.ty.failure().is_some() {
            self.alive();
            return;
        }
        if let Some(f) = self.ty.table.last_error {
            // SAFETY: the plugin's function.
            let p = unsafe { f() };
            if !p.is_null() {
                let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
                self.ty.free(p);
                let why = format!("{what}: {s}");
                self.ty.fail(why.clone());
                self.failed = Some(why);
            }
        }
    }

    /// The periodic work (about once a second).
    pub fn tick(&mut self) {
        if !self.alive() {
            return;
        }
        if let Some(f) = self.ty.table.svc_tick {
            // SAFETY: the plugin's function on its own service.
            unsafe { f(self.svc) };
            self.check("svc_tick");
        }
    }

    /// The view: asked again from the plugin, kept when unchanged.
    pub fn view(&mut self, viewport: &Viewport) -> Option<&View> {
        if !self.alive() {
            return self.view.as_ref();
        }
        let f = self.ty.table.svc_view?;
        let vp =
            CString::new(serde_json::to_string(viewport).unwrap_or_default()).unwrap_or_default();
        // SAFETY: the plugin's function on its own service, a borrowed
        // string; the result is freed with the plugin's `free_str`.
        let p = unsafe { f(self.svc, self.rev, vp.as_ptr()) };
        if p.is_null() {
            self.check("svc_view");
        } else {
            let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
            self.ty.free(p);
            match serde_json::from_str::<Value>(&s) {
                Ok(v) => {
                    self.rev = v.get("rev").and_then(Value::as_u64).unwrap_or(self.rev + 1);
                    match serde_json::from_value::<View>(v) {
                        Ok(view) => self.view = Some(view),
                        Err(e) => log::warn!("plugin {}: view: {e}", self.ty.type_id()),
                    }
                }
                Err(e) => log::warn!("plugin {}: view: {e}", self.ty.type_id()),
            }
        }
        self.view.as_ref()
    }

    /// The last view, without asking.
    pub fn last_view(&self) -> Option<&View> {
        self.view.as_ref()
    }

    /// A command; the effects the plugin answers with.
    pub fn command(&mut self, cmd: &Command) -> Vec<Effect> {
        if !self.alive() {
            return Vec::new();
        }
        let Some(f) = self.ty.table.svc_command else {
            return Vec::new();
        };
        let c = CString::new(serde_json::to_string(cmd).unwrap_or_default()).unwrap_or_default();
        // SAFETY: as `view`.
        let p = unsafe { f(self.svc, c.as_ptr()) };
        if p.is_null() {
            self.check("svc_command");
            return Vec::new();
        }
        let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
        self.ty.free(p);
        // one effect the host does not know must not lose the others
        match serde_json::from_str::<Vec<Value>>(&s) {
            Ok(list) => list
                .into_iter()
                .map(|e| match serde_json::from_value::<Effect>(e.clone()) {
                    Ok(e) => e,
                    Err(_) => {
                        let name = e.get("effect").and_then(Value::as_str).unwrap_or("?");
                        Effect::Notice {
                            text: format!(
                                "{}: effect {name} is not supported yet",
                                self.ty.type_id()
                            ),
                        }
                    }
                })
                .collect(),
            Err(e) => {
                self.fail_with(format!("svc_command: {e}"));
                Vec::new()
            }
        }
    }

    fn fail_with(&mut self, why: String) {
        self.ty.fail(why.clone());
        self.failed = Some(why);
    }
}

impl Drop for PluginService {
    fn drop(&mut self) {
        if let Some(f) = self.ty.table.svc_destroy {
            // SAFETY: made by `svc_create`, destroyed once; the host table
            // is still alive (dropped after this).
            unsafe { f(self.svc) };
        }
        let _ = &self.host;
    }
}

fn wall_clock() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

// ── The host table ───────────────────────────────────────────────────────

/// # Safety
/// `ctx` is a `Ctx` of a live service.
unsafe fn ctx<'a>(c: *mut c_void) -> &'a Ctx {
    unsafe { &*(c as *const Ctx) }
}

/// # Safety
/// `p` is NULL or a NUL-terminated string borrowed for the call.
unsafe fn s(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

fn lock(c: &Ctx) -> std::sync::MutexGuard<'_, Inner> {
    c.inner.lock().unwrap_or_else(|e| e.into_inner())
}

unsafe extern "C" fn h_log(c: *mut c_void, level: c_int, text: *const c_char) {
    // SAFETY: the interface's contract (here and in every `h_*`).
    let (c, text) = unsafe { (ctx(c), s(text)) };
    match level {
        1 => log::error!("plugin {}: {text}", c.id),
        2 => log::warn!("plugin {}: {text}", c.id),
        3 => log::info!("plugin {}: {text}", c.id),
        _ => log::debug!("plugin {}: {text}", c.id),
    }
}

unsafe extern "C" fn h_report(c: *mut c_void, level: c_int, text: *const c_char) {
    let (c, text) = unsafe { (ctx(c), s(text)) };
    lock(c).out.events.push((level, text));
}

unsafe extern "C" fn h_count(c: *mut c_void, counter: *const c_char, n: i64) {
    let (c, counter) = unsafe { (ctx(c), s(counter)) };
    let counter: String = counter
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if !counter.is_empty() {
        lock(c).out.counts.push((counter, n));
    }
}

unsafe extern "C" fn h_notify(
    c: *mut c_void,
    title: *const c_char,
    body: *const c_char,
    urgent: c_int,
) {
    let (c, title, body) = unsafe { (ctx(c), s(title), s(body)) };
    lock(c).out.notify.push((title, body, urgent != 0));
}

unsafe extern "C" fn h_bell(c: *mut c_void) {
    lock(unsafe { ctx(c) }).out.bell = true;
}

unsafe extern "C" fn h_wake(c: *mut c_void) {
    unsafe { ctx(c) }.wake.store(true, Ordering::Relaxed);
}

/// A file name inside the messages folder: no folders, no `..`.
fn plain_name(name: &str) -> Option<&str> {
    let ok = !name.is_empty()
        && !name.contains(['/', '\\'])
        && name != "."
        && name != ".."
        && !name.starts_with('.');
    ok.then_some(name)
}

fn append(dir: &Path, name: &str, line: &str) -> Result<(), String> {
    use std::io::Write;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(name);
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    writeln!(f, "{}", line.replace('\n', " ")).map_err(|e| format!("{}: {e}", path.display()))
}

unsafe extern "C" fn h_append_line(
    c: *mut c_void,
    file: *const c_char,
    line: *const c_char,
) -> c_int {
    let (c, file, line) = unsafe { (ctx(c), s(file), s(line)) };
    let mut i = lock(c);
    let Some(name) = plain_name(&file) else {
        i.out
            .errors
            .push(format!("append_line: not a file name: {file:?}"));
        return -1;
    };
    match append(&i.dirs.messages.clone(), name, &line) {
        Ok(()) => 0,
        Err(e) => {
            i.out.errors.push(e);
            -1
        }
    }
}

/// The record's day-file line: `v`, `mode` and `utc` first (`utc` the
/// record's, else the clock's, as `YYYY-MM-DDTHH:MM:SSZ`), then the
/// record's own fields; and its UTC second.
pub fn record_line(mode: &str, record: &Value, clock: f64) -> Result<(String, i64), String> {
    let Some(o) = record.as_object() else {
        return Err("a record is a JSON object".into());
    };
    let utc = match o.get("utc") {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(clock).floor() as i64,
        Some(Value::String(t)) => {
            crate::dsc::time::parse_iso_utc(t).ok_or_else(|| format!("utc: {t:?}"))?
        }
        _ => clock.floor() as i64,
    };
    let mut line = format!(
        "{{\"v\":1,\"mode\":{},\"utc\":\"{}\"",
        Value::from(mode),
        crate::dsc::time::iso_utc(utc)
    );
    for (k, v) in o {
        if matches!(k.as_str(), "v" | "mode" | "utc") {
            continue;
        }
        line.push(',');
        line.push_str(&Value::from(k.as_str()).to_string());
        line.push(':');
        line.push_str(&v.to_string());
    }
    line.push('}');
    Ok((line, utc))
}

unsafe extern "C" fn h_emit_record(c: *mut c_void, json: *const c_char) -> c_int {
    let (c, json) = unsafe { (ctx(c), s(json)) };
    let mut i = lock(c);
    let record: Value = match serde_json::from_str(&json) {
        Ok(v) => v,
        Err(e) => {
            i.out.errors.push(format!("emit_record: {e}"));
            return -1;
        }
    };
    let (line, utc) = match record_line(&c.mode, &record, i.clock) {
        Ok(l) => l,
        Err(e) => {
            i.out.errors.push(format!("emit_record: {e}"));
            return -1;
        }
    };
    let name = crate::dsc::time::day_file_name(utc, (i.offset)(utc));
    match append(&i.dirs.messages.clone(), &name, &line) {
        Ok(()) => {
            i.out.records += 1;
            0
        }
        Err(e) => {
            i.out.errors.push(e);
            -1
        }
    }
}

unsafe extern "C" fn h_clock(c: *mut c_void) -> f64 {
    lock(unsafe { ctx(c) }).clock
}

unsafe extern "C" fn h_picture_begin(
    c: *mut c_void,
    id: *const c_char,
    width: u32,
    format: *const c_char,
    title: *const c_char,
) -> c_int {
    let (c, id, format, title) = unsafe { (ctx(c), s(id), s(format), s(title)) };
    let bpp = match format.as_str() {
        "gray8" => 1,
        "rgb24" => 3,
        _ => return -1,
    };
    if id.is_empty() || width == 0 || width > MAX_PICTURE_WIDTH {
        return -1;
    }
    lock(c).out.pictures.push(PicEvent::Begin {
        id,
        width,
        bpp,
        title,
    });
    0
}

unsafe extern "C" fn h_picture_rows(
    c: *mut c_void,
    id: *const c_char,
    rows: *const u8,
    len: usize,
) -> c_int {
    let (c, id) = unsafe { (ctx(c), s(id)) };
    if rows.is_null() || len == 0 {
        return 0;
    }
    // SAFETY: the plugin's bytes, borrowed for the call.
    let bytes = unsafe { std::slice::from_raw_parts(rows, len) }.to_vec();
    lock(c).out.pictures.push(PicEvent::Rows { id, bytes });
    0
}

unsafe extern "C" fn h_picture_end(c: *mut c_void, id: *const c_char) -> c_int {
    let (c, id) = unsafe { (ctx(c), s(id)) };
    lock(c).out.pictures.push(PicEvent::End { id });
    0
}

unsafe extern "C" fn h_post_effects(c: *mut c_void, json: *const c_char) -> c_int {
    let (c, json) = unsafe { (ctx(c), s(json)) };
    match serde_json::from_str::<Vec<shellsdr_plugin::Effect>>(&json) {
        Ok(v) => {
            lock(c).out.effects.extend(v);
            0
        }
        Err(_) => -1,
    }
}

fn c_json(v: &Value) -> *mut c_char {
    CString::new(v.to_string()).map_or(std::ptr::null_mut(), CString::into_raw)
}

unsafe extern "C" fn h_location(c: *mut c_void) -> *mut c_char {
    match lock(unsafe { ctx(c) }).location {
        Some((lat, lon)) => c_json(&serde_json::json!({"lat": lat, "lon": lon})),
        None => std::ptr::null_mut(),
    }
}

unsafe extern "C" fn h_dirs(c: *mut c_void) -> *mut c_char {
    let d = lock(unsafe { ctx(c) }).dirs.clone();
    c_json(&serde_json::to_value(d).unwrap_or_default())
}

unsafe extern "C" fn h_free(_: *mut c_void, p: *mut c_char) {
    if !p.is_null() {
        // SAFETY: made by `c_json` with `CString::into_raw`.
        drop(unsafe { CString::from_raw(p) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_line_puts_v_mode_and_utc_first() {
        let r = serde_json::json!({"khz": 7030.0, "utc": 1_700_000_000.4, "vfo": "A"});
        let (line, utc) = record_line("beacon", &r, 5.0).unwrap();
        assert_eq!(utc, 1_700_000_000);
        assert!(
            line.starts_with(r#"{"v":1,"mode":"beacon","utc":"2023-11-14T22:13:20Z","#),
            "{line}"
        );
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["khz"], 7030.0);
        assert_eq!(v["vfo"], "A");
    }

    #[test]
    fn a_record_without_utc_gets_the_clock_and_a_non_object_is_refused() {
        let (line, utc) = record_line("x", &serde_json::json!({"a": 1}), 86_400.9).unwrap();
        assert_eq!(utc, 86_400);
        assert!(line.contains(r#""utc":"1970-01-02T00:00:00Z""#), "{line}");
        assert!(record_line("x", &serde_json::json!([1]), 0.0).is_err());
        assert!(record_line("x", &serde_json::json!({"utc": "noon"}), 0.0).is_err());
    }

    #[test]
    fn only_plain_names_are_written_to() {
        assert_eq!(plain_name("log.txt"), Some("log.txt"));
        for bad in ["", "..", "a/b", "../x", ".hidden", "a\\b"] {
            assert_eq!(plain_name(bad), None, "{bad}");
        }
    }
}
