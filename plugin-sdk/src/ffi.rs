//! The C interface of `include/shellsdr_plugin.h`, as Rust types (ABI 1.0).
//!
//! The header is the source of truth; these mirrors are checked against it
//! by ShellSDR's tests (a C plugin built from the header is loaded). Every
//! function pointer is an `Option`: NULL is `None`.

#![allow(non_camel_case_types)]

use std::ffi::{c_char, c_int, c_void};

pub use num_complex::Complex32 as ssdr_cf32;

/// `SSDR_ABI_MAJOR`.
pub const ABI_MAJOR: u32 = 1;
/// `SSDR_ABI_MINOR`.
pub const ABI_MINOR: u32 = 1;
/// What `proc_process` returns on a failure.
pub const SSDR_ERROR: usize = usize::MAX;
/// `ssdr_block.flags`: samples were lost before this block.
pub const SSDR_GAP: u32 = 1;
/// `ssdr_frame.kind`.
pub const SSDR_FRAME_DATA: u32 = 0;
pub const SSDR_FRAME_PLOT: u32 = 1;
pub const SSDR_FRAME_STATUS: u32 = 2;
/// The exported symbol's name (NUL-terminated).
pub const ENTRY_SYMBOL: &[u8] = b"shellsdr_plugin_v1\0";

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ssdr_block {
    pub key: *const c_char,
    pub hz: f64,
    pub rate_hz: f64,
    pub iq: *const ssdr_cf32,
    pub n: usize,
    pub t0: f64,
    pub flags: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ssdr_frame {
    pub kind: u32,
    pub id: *const c_char,
    pub data: *const u8,
    pub len: usize,
    pub t: f64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct ssdr_meters {
    pub level_db: f32,
    pub agc_gain_db: f32,
    pub decoder_level: f32,
    pub decoding: c_int,
}

/// Opaque: a plugin's DSP half.
#[repr(C)]
pub struct ssdr_proc {
    _private: [u8; 0],
}

/// Opaque: a plugin's service half.
#[repr(C)]
pub struct ssdr_svc {
    _private: [u8; 0],
}

#[repr(C)]
pub struct ssdr_host {
    pub abi_major: u32,
    pub abi_minor: u32,
    pub ctx: *mut c_void,
    pub log: Option<unsafe extern "C" fn(*mut c_void, c_int, *const c_char)>,
    pub report: Option<unsafe extern "C" fn(*mut c_void, c_int, *const c_char)>,
    pub count: Option<unsafe extern "C" fn(*mut c_void, *const c_char, i64)>,
    pub notify: Option<unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char, c_int)>,
    pub bell: Option<unsafe extern "C" fn(*mut c_void)>,
    pub wake: Option<unsafe extern "C" fn(*mut c_void)>,
    pub append_line:
        Option<unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int>,
    pub emit_record: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int>,
    pub clock: Option<unsafe extern "C" fn(*mut c_void) -> f64>,
    pub location: Option<unsafe extern "C" fn(*mut c_void) -> *mut c_char>,
    pub dirs: Option<unsafe extern "C" fn(*mut c_void) -> *mut c_char>,
    pub host_free: Option<unsafe extern "C" fn(*mut c_void, *mut c_char)>,
    pub picture_begin: Option<
        unsafe extern "C" fn(
            *mut c_void,
            *const c_char,
            u32,
            *const c_char,
            *const c_char,
        ) -> c_int,
    >,
    pub picture_rows:
        Option<unsafe extern "C" fn(*mut c_void, *const c_char, *const u8, usize) -> c_int>,
    pub picture_end: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int>,
    /// ABI 1.1 (0.6.13-b): effects the service asks for outside a command
    /// (JSON list, as `svc_command`'s answer). Read only when the host's
    /// `abi_minor` is 1 or more: an older host's table ends before it.
    pub post_effects: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int>,
}

#[repr(C)]
pub struct ssdr_plugin {
    pub abi_major: u32,
    pub abi_minor: u32,
    pub id: *const c_char,
    pub describe: *const c_char,

    pub normalize: Option<unsafe extern "C" fn(*const c_char, *const c_char) -> *mut c_char>,
    pub facts: Option<unsafe extern "C" fn(*const c_char) -> *mut c_char>,
    pub plan: Option<unsafe extern "C" fn(*const c_char, f64, f64, f64, f64) -> *mut c_char>,

    pub proc_create: Option<unsafe extern "C" fn(*const c_char, *const c_char) -> *mut ssdr_proc>,
    pub proc_update: Option<unsafe extern "C" fn(*mut ssdr_proc, *const c_char) -> c_int>,
    pub proc_process: Option<
        unsafe extern "C" fn(*mut ssdr_proc, *const ssdr_block, usize, *mut f32, usize) -> usize,
    >,
    pub proc_take: Option<unsafe extern "C" fn(*mut ssdr_proc, *mut *const ssdr_frame) -> usize>,
    pub free_frames: Option<unsafe extern "C" fn(*mut ssdr_proc)>,
    pub proc_meters: Option<unsafe extern "C" fn(*const ssdr_proc, *mut ssdr_meters)>,
    pub proc_finish: Option<unsafe extern "C" fn(*mut ssdr_proc)>,
    pub proc_destroy: Option<unsafe extern "C" fn(*mut ssdr_proc)>,

    pub svc_create: Option<unsafe extern "C" fn(*const ssdr_host) -> *mut ssdr_svc>,
    pub svc_input: Option<unsafe extern "C" fn(*mut ssdr_svc, *const c_char, *const ssdr_frame)>,
    pub svc_tick: Option<unsafe extern "C" fn(*mut ssdr_svc)>,
    pub svc_view: Option<unsafe extern "C" fn(*mut ssdr_svc, u64, *const c_char) -> *mut c_char>,
    pub svc_command: Option<unsafe extern "C" fn(*mut ssdr_svc, *const c_char) -> *mut c_char>,
    pub svc_destroy: Option<unsafe extern "C" fn(*mut ssdr_svc)>,

    pub free_str: Option<unsafe extern "C" fn(*mut c_char)>,
    pub last_error: Option<unsafe extern "C" fn() -> *mut c_char>,
}

/// The type of `shellsdr_plugin_v1`.
pub type EntryFn = unsafe extern "C" fn() -> *const ssdr_plugin;
