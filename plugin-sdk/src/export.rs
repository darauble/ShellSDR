//! The C entry points [`export_plugin!`](crate::export_plugin) writes: each
//! one parses its arguments, calls the plugin's safe code inside a panic
//! guard and turns a failure into the interface's failure value with the
//! reason kept for `last_error`.

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_int};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Once, OnceLock};

use crate::ffi::*;
use crate::{
    Block, Command, Frame, FrameKind, Grant, Host, NoService, Plugin, Proc, Service, Settings,
    Tuning, VfoInfo, Viewport,
};

thread_local! {
    static LAST_ERROR: RefCell<Option<String>> = const { RefCell::new(None) };
    static PANIC_AT: RefCell<Option<String>> = const { RefCell::new(None) };
}

static QUIET_PANICS: Once = Once::new();

/// A panic inside the plugin is a failure ShellSDR reports: the hook (of
/// the plugin's own standard library) keeps the message instead of
/// printing it over ShellSDR's screen.
fn quiet_panics() {
    QUIET_PANICS.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            let msg = info
                .payload()
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "panic".into());
            let at = info
                .location()
                .map(|l| format!(" at {}:{}", l.file(), l.line()))
                .unwrap_or_default();
            PANIC_AT.with(|p| *p.borrow_mut() = Some(format!("panic: {msg}{at}")));
        }));
    });
}

fn set_error(e: String) {
    LAST_ERROR.with(|l| *l.borrow_mut() = Some(e));
}

/// Run `f`; on an error or a panic keep the reason and give `fail`.
fn guard<R>(fail: R, f: impl FnOnce() -> Result<R, String>) -> R {
    quiet_panics();
    // a call's error is its own: after a void call ShellSDR asks
    // `last_error`, which must not tell an earlier call's
    LAST_ERROR.with(|l| l.borrow_mut().take());
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => {
            set_error(e);
            fail
        }
        Err(_) => {
            let e = PANIC_AT
                .with(|p| p.borrow_mut().take())
                .unwrap_or_else(|| "panic".into());
            set_error(e);
            fail
        }
    }
}

/// A borrowed C string as `&str`.
///
/// # Safety
/// `p` is NULL or a valid NUL-terminated string for the call.
unsafe fn text<'a>(p: *const c_char) -> Result<Option<&'a str>, String> {
    if p.is_null() {
        return Ok(None);
    }
    // SAFETY: the caller's contract.
    unsafe { CStr::from_ptr(p) }
        .to_str()
        .map(Some)
        .map_err(|e| format!("not UTF-8: {e}"))
}

/// Settings from a borrowed JSON string.
unsafe fn settings(p: *const c_char) -> Result<Settings, String> {
    // SAFETY: the caller's contract.
    let s = unsafe { text(p) }?.ok_or("settings are NULL")?;
    serde_json::from_str(s).map_err(|e| format!("settings: {e}"))
}

fn out(s: String) -> Result<*mut c_char, String> {
    CString::new(s)
        .map(CString::into_raw)
        .map_err(|_| "a NUL inside a string".into())
}

fn json(v: &impl serde::Serialize) -> Result<*mut c_char, String> {
    out(serde_json::to_string(v).map_err(|e| e.to_string())?)
}

/// The static table (one plugin per library).
struct Table(ssdr_plugin);
// SAFETY: the table is immutable after it is built; its pointers are to
// leaked, immutable strings and to functions.
unsafe impl Send for Table {}
unsafe impl Sync for Table {}

static TABLE: OnceLock<Table> = OnceLock::new();

/// The table of plugin `P` (`shellsdr_plugin_v1`).
pub fn table<P: Plugin>() -> *const ssdr_plugin {
    let t = TABLE.get_or_init(|| {
        let leak = |s: String| CString::new(s).unwrap_or_default().into_raw() as *const c_char;
        let has_service =
            std::any::TypeId::of::<P::Service>() != std::any::TypeId::of::<NoService>();
        let describe = guard(String::new(), || {
            serde_json::to_string(&P::describe()).map_err(|e| e.to_string())
        });
        Table(ssdr_plugin {
            abi_major: ABI_MAJOR,
            abi_minor: ABI_MINOR,
            id: leak(P::ID.to_string()),
            describe: leak(describe),
            normalize: Some(normalize::<P>),
            facts: Some(facts::<P>),
            plan: Some(plan::<P>),
            proc_create: Some(proc_create::<P>),
            proc_update: Some(proc_update::<P>),
            proc_process: Some(proc_process::<P>),
            proc_take: Some(proc_take::<P>),
            free_frames: Some(free_frames::<P>),
            proc_meters: Some(proc_meters::<P>),
            proc_finish: Some(proc_finish::<P>),
            proc_destroy: Some(proc_destroy::<P>),
            svc_create: has_service.then_some(svc_create::<P> as _),
            svc_input: has_service.then_some(svc_input::<P> as _),
            svc_tick: has_service.then_some(svc_tick::<P> as _),
            svc_view: has_service.then_some(svc_view::<P> as _),
            svc_command: has_service.then_some(svc_command::<P> as _),
            svc_destroy: has_service.then_some(svc_destroy::<P> as _),
            free_str: Some(free_str),
            last_error: Some(last_error),
        })
    });
    &t.0
}

unsafe extern "C" fn normalize<P: Plugin>(s: *const c_char, changed: *const c_char) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        // SAFETY: borrowed strings from ShellSDR.
        let mut s = unsafe { settings(s) }?;
        let changed = unsafe { text(changed) }?;
        P::normalize(&mut s, changed);
        json(&s)
    })
}

unsafe extern "C" fn facts<P: Plugin>(s: *const c_char) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        // SAFETY: a borrowed string from ShellSDR.
        let s = unsafe { settings(s) }?;
        json(&P::facts(&s))
    })
}

unsafe extern "C" fn plan<P: Plugin>(
    s: *const c_char,
    vfo_hz: f64,
    center_hz: f64,
    source_rate_hz: f64,
    band_hz: f64,
) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        // SAFETY: a borrowed string from ShellSDR.
        let s = unsafe { settings(s) }?;
        let at = Tuning {
            vfo_hz,
            center_hz,
            source_rate_hz,
            band_hz,
        };
        json(&P::plan(&s, &at))
    })
}

/// A proc and what it handed out last.
struct ProcBox<T> {
    proc: T,
    /// Audio that did not fit the host's buffer, given with the next call.
    pending: Vec<f32>,
    frames: Vec<Frame>,
    ids: Vec<CString>,
    raw: Vec<ssdr_frame>,
}

unsafe fn proc_ref<'a, T>(p: *mut ssdr_proc) -> Result<&'a mut ProcBox<T>, String> {
    if p.is_null() {
        return Err("proc is NULL".into());
    }
    // SAFETY: `p` came from `proc_create` of this plugin and is not freed.
    Ok(unsafe { &mut *(p as *mut ProcBox<T>) })
}

unsafe extern "C" fn proc_create<P: Plugin>(
    s: *const c_char,
    grant: *const c_char,
) -> *mut ssdr_proc {
    guard(std::ptr::null_mut(), || {
        // SAFETY: borrowed strings from ShellSDR.
        let s = unsafe { settings(s) }?;
        let g = unsafe { text(grant) }?.ok_or("grant is NULL")?;
        let g: Grant = serde_json::from_str(g).map_err(|e| format!("grant: {e}"))?;
        let proc = P::create_proc(&s, &g)?;
        let b = Box::new(ProcBox {
            proc,
            pending: Vec::new(),
            frames: Vec::new(),
            ids: Vec::new(),
            raw: Vec::new(),
        });
        Ok(Box::into_raw(b) as *mut ssdr_proc)
    })
}

unsafe extern "C" fn proc_update<P: Plugin>(p: *mut ssdr_proc, s: *const c_char) -> c_int {
    guard(-1, || {
        // SAFETY: the proc and a borrowed string from ShellSDR.
        let b = unsafe { proc_ref::<P::Proc>(p) }?;
        let s = unsafe { settings(s) }?;
        Ok(c_int::from(b.proc.update(&s)))
    })
}

unsafe extern "C" fn proc_process<P: Plugin>(
    p: *mut ssdr_proc,
    blocks: *const ssdr_block,
    nblocks: usize,
    audio: *mut f32,
    audio_cap: usize,
) -> usize {
    guard(SSDR_ERROR, || {
        // SAFETY: the proc and the blocks ShellSDR passes for this call.
        let b = unsafe { proc_ref::<P::Proc>(p) }?;
        let raw: &[ssdr_block] = if nblocks == 0 || blocks.is_null() {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(blocks, nblocks) }
        };
        let mut list = Vec::with_capacity(raw.len());
        for r in raw {
            let iq = if r.n == 0 || r.iq.is_null() {
                &[][..]
            } else {
                unsafe { std::slice::from_raw_parts(r.iq, r.n) }
            };
            list.push(Block {
                key: unsafe { text(r.key) }?.unwrap_or(""),
                hz: r.hz,
                rate_hz: r.rate_hz,
                iq,
                t0: r.t0,
                gap: r.flags & SSDR_GAP != 0,
            });
        }
        let mut a = std::mem::take(&mut b.pending);
        b.proc.process(&list, &mut a);
        let n = a.len().min(audio_cap);
        if n > 0 && !audio.is_null() {
            // SAFETY: ShellSDR's buffer holds `audio_cap` floats.
            unsafe { std::ptr::copy_nonoverlapping(a.as_ptr(), audio, n) };
        }
        b.pending = a.split_off(n.min(a.len()));
        Ok(n)
    })
}

unsafe extern "C" fn proc_take<P: Plugin>(
    p: *mut ssdr_proc,
    frames: *mut *const ssdr_frame,
) -> usize {
    guard(0, || {
        // SAFETY: the proc from ShellSDR.
        let b = unsafe { proc_ref::<P::Proc>(p) }?;
        b.frames = b.proc.take();
        b.ids = b
            .frames
            .iter()
            .map(|f| CString::new(f.id.clone()).unwrap_or_default())
            .collect();
        b.raw = b
            .frames
            .iter()
            .zip(&b.ids)
            .map(|(f, id)| ssdr_frame {
                kind: match f.kind {
                    FrameKind::Data => SSDR_FRAME_DATA,
                    FrameKind::Plot => SSDR_FRAME_PLOT,
                    FrameKind::Status => SSDR_FRAME_STATUS,
                },
                id: id.as_ptr(),
                data: f.data.as_ptr(),
                len: f.data.len(),
                t: f.t,
            })
            .collect();
        if !frames.is_null() {
            // SAFETY: ShellSDR's out pointer.
            unsafe { *frames = b.raw.as_ptr() };
        }
        Ok(b.raw.len())
    })
}

unsafe extern "C" fn free_frames<P: Plugin>(p: *mut ssdr_proc) {
    guard((), || {
        // SAFETY: the proc from ShellSDR.
        let b = unsafe { proc_ref::<P::Proc>(p) }?;
        b.raw.clear();
        b.ids.clear();
        b.frames.clear();
        Ok(())
    })
}

unsafe extern "C" fn proc_meters<P: Plugin>(p: *const ssdr_proc, out: *mut ssdr_meters) {
    guard((), || {
        // SAFETY: the proc from ShellSDR, read only.
        let b = unsafe { proc_ref::<P::Proc>(p as *mut ssdr_proc) }?;
        let m = b.proc.meters();
        if !out.is_null() {
            // SAFETY: ShellSDR's out pointer.
            unsafe {
                *out = ssdr_meters {
                    level_db: m.level_db,
                    agc_gain_db: m.agc_gain_db.unwrap_or(f32::NAN),
                    decoder_level: m.decoder.map_or(-1.0, |d| d.level),
                    decoding: c_int::from(m.decoder.is_some_and(|d| d.decoding)),
                }
            };
        }
        Ok(())
    })
}

unsafe extern "C" fn proc_finish<P: Plugin>(p: *mut ssdr_proc) {
    guard((), || {
        // SAFETY: the proc from ShellSDR.
        let b = unsafe { proc_ref::<P::Proc>(p) }?;
        b.proc.finish();
        Ok(())
    })
}

unsafe extern "C" fn proc_destroy<P: Plugin>(p: *mut ssdr_proc) {
    guard((), || {
        if !p.is_null() {
            // SAFETY: made by `proc_create` and destroyed once.
            drop(unsafe { Box::from_raw(p as *mut ProcBox<P::Proc>) });
        }
        Ok(())
    })
}

/// A service and the view it last gave.
struct SvcBox<S> {
    svc: S,
    rev: u64,
    last: String,
}

unsafe fn svc_ref<'a, S>(p: *mut ssdr_svc) -> Result<&'a mut SvcBox<S>, String> {
    if p.is_null() {
        return Err("service is NULL".into());
    }
    // SAFETY: `p` came from `svc_create` of this plugin and is not freed.
    Ok(unsafe { &mut *(p as *mut SvcBox<S>) })
}

unsafe extern "C" fn svc_create<P: Plugin>(host: *const ssdr_host) -> *mut ssdr_svc {
    guard(std::ptr::null_mut(), || {
        if host.is_null() {
            return Err("host is NULL".into());
        }
        // SAFETY: ShellSDR's table, valid while the plugin is loaded.
        let svc = P::create_service(unsafe { Host::from_raw(host) })?;
        let b = Box::new(SvcBox {
            svc,
            rev: 0,
            last: String::new(),
        });
        Ok(Box::into_raw(b) as *mut ssdr_svc)
    })
}

/// A frame from ShellSDR as the SDK's.
///
/// # Safety
/// `f` points to a valid frame for the call.
unsafe fn frame_of(f: &ssdr_frame) -> Result<Frame, String> {
    let data = if f.len == 0 || f.data.is_null() {
        Vec::new()
    } else {
        // SAFETY: the caller's contract.
        unsafe { std::slice::from_raw_parts(f.data, f.len) }.to_vec()
    };
    Ok(Frame {
        kind: match f.kind {
            SSDR_FRAME_PLOT => FrameKind::Plot,
            SSDR_FRAME_STATUS => FrameKind::Status,
            _ => FrameKind::Data,
        },
        // SAFETY: the caller's contract.
        id: unsafe { text(f.id) }?.unwrap_or("").to_string(),
        data,
        t: f.t,
    })
}

unsafe extern "C" fn svc_input<P: Plugin>(
    p: *mut ssdr_svc,
    vfo: *const c_char,
    frame: *const ssdr_frame,
) {
    guard((), || {
        // SAFETY: the service, a borrowed string and frame from ShellSDR.
        let b = unsafe { svc_ref::<P::Service>(p) }?;
        let vfo: VfoInfo = match unsafe { text(vfo) }? {
            Some(s) => serde_json::from_str(s).map_err(|e| format!("vfo: {e}"))?,
            None => VfoInfo::default(),
        };
        if frame.is_null() {
            return Err("frame is NULL".into());
        }
        let f = unsafe { frame_of(&*frame) }?;
        b.svc.input(&vfo, &f);
        Ok(())
    })
}

unsafe extern "C" fn svc_tick<P: Plugin>(p: *mut ssdr_svc) {
    guard((), || {
        // SAFETY: the service from ShellSDR.
        let b = unsafe { svc_ref::<P::Service>(p) }?;
        b.svc.tick();
        Ok(())
    })
}

unsafe extern "C" fn svc_view<P: Plugin>(
    p: *mut ssdr_svc,
    have_rev: u64,
    viewport: *const c_char,
) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        // SAFETY: the service and a borrowed string from ShellSDR.
        let b = unsafe { svc_ref::<P::Service>(p) }?;
        let vp: Viewport = match unsafe { text(viewport) }? {
            Some(s) if !s.is_empty() => serde_json::from_str(s).unwrap_or_default(),
            _ => Viewport::default(),
        };
        let view = b.svc.view(&vp);
        let mut v = serde_json::to_value(&view).map_err(|e| e.to_string())?;
        let body = v.to_string();
        if body != b.last {
            b.last = body;
            b.rev += 1;
        } else if have_rev == b.rev {
            // unchanged: NULL without an error
            return Ok(std::ptr::null_mut());
        }
        if let Some(o) = v.as_object_mut() {
            o.insert("rev".into(), b.rev.into());
        }
        out(v.to_string())
    })
}

unsafe extern "C" fn svc_command<P: Plugin>(p: *mut ssdr_svc, cmd: *const c_char) -> *mut c_char {
    guard(std::ptr::null_mut(), || {
        // SAFETY: the service and a borrowed string from ShellSDR.
        let b = unsafe { svc_ref::<P::Service>(p) }?;
        let c = unsafe { text(cmd) }?.ok_or("command is NULL")?;
        let c: Command = serde_json::from_str(c).map_err(|e| format!("command: {e}"))?;
        let effects = b.svc.command(&c);
        if effects.is_empty() {
            return Ok(std::ptr::null_mut());
        }
        json(&effects)
    })
}

unsafe extern "C" fn svc_destroy<P: Plugin>(p: *mut ssdr_svc) {
    guard((), || {
        if !p.is_null() {
            // SAFETY: made by `svc_create` and destroyed once.
            drop(unsafe { Box::from_raw(p as *mut SvcBox<P::Service>) });
        }
        Ok(())
    })
}

unsafe extern "C" fn free_str(s: *mut c_char) {
    if !s.is_null() {
        // SAFETY: made by `CString::into_raw` in this library.
        drop(unsafe { CString::from_raw(s) });
    }
}

unsafe extern "C" fn last_error() -> *mut c_char {
    LAST_ERROR
        .with(|l| l.borrow_mut().take())
        .and_then(|e| CString::new(e).ok())
        .map_or(std::ptr::null_mut(), CString::into_raw)
}

/// Export `$plugin` (a type implementing [`Plugin`](crate::Plugin)) as this
/// library's ShellSDR plugin: writes `shellsdr_plugin_v1`.
#[macro_export]
macro_rules! export_plugin {
    ($plugin:ty) => {
        #[cfg(panic = "abort")]
        compile_error!(
            "a ShellSDR plugin must be built with panic = \"unwind\": with abort a panic stops ShellSDR"
        );

        /// The ShellSDR plugin entry point (ABI 1).
        #[unsafe(no_mangle)]
        pub extern "C" fn shellsdr_plugin_v1() -> *const $crate::ffi::ssdr_plugin {
            $crate::export::table::<$plugin>()
        }
    };
}
