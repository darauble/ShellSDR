//! VFO types from plugins (0.6.1-b, spec 47): a shared library in a plugin
//! folder that exports `shellsdr_plugin_v1` (the C interface of
//! `plugin-sdk/include/shellsdr_plugin.h`) becomes a [`VfoType`] the
//! engine, bookmarks, the profile, the scheduler and the type picker see as
//! any other. Its DSP half runs behind [`processor::PluginProcessor`],
//! which cuts out the channels the plugin asked for (`grant`).
//!
//! Plugins are read once, at the first use of the registry; a new one
//! needs a restart. A failure (an error, a caught panic) disables the
//! plugin for the rest of the run: its type turns unavailable with the
//! reason, its VFOs fall silent, ShellSDR keeps running (47.12).

pub mod grant;
pub mod loader;
pub mod processor;
pub mod run;
pub mod service;

use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use shellsdr_plugin::ffi::ssdr_plugin;
use shellsdr_plugin::{Describe, Facts, Native, Plan};

use super::{Availability, NativeOutput, Schema, Settings, VfoProcessor, VfoType};

pub use loader::Entry;

/// A loaded plugin's type.
pub struct PluginType {
    id: &'static str,
    token: &'static str,
    pub file: PathBuf,
    pub describe: Describe,
    schema: Schema,
    pub(crate) table: &'static ssdr_plugin,
    /// Kept loaded for the rest of the run (the table points into it).
    _lib: libloading::Library,
    failed: OnceLock<String>,
    facts: Mutex<HashMap<String, Facts>>,
}

// SAFETY: the table is immutable and its functions are callable from any
// thread (the interface's rule for the type functions; a proc is used by
// one thread at a time, which `PluginProcessor` guarantees).
unsafe impl Send for PluginType {}
unsafe impl Sync for PluginType {}

impl PluginType {
    pub(crate) fn new(
        id: String,
        file: PathBuf,
        describe: Describe,
        schema: Schema,
        table: &'static ssdr_plugin,
        lib: libloading::Library,
    ) -> Self {
        let token = if describe.token.is_empty() {
            id.to_lowercase()
        } else {
            describe.token.clone()
        };
        Self {
            id: Box::leak(id.into_boxed_str()),
            token: Box::leak(token.into_boxed_str()),
            file,
            describe,
            schema,
            table,
            _lib: lib,
            failed: OnceLock::new(),
            facts: Mutex::new(HashMap::new()),
        }
    }

    /// Why the plugin was disabled, if it was.
    /// The type's id (as `VfoType::id`).
    pub fn type_id(&self) -> &'static str {
        self.id
    }

    /// The short name for folders and files.
    pub fn token(&self) -> &'static str {
        self.token
    }

    pub fn failure(&self) -> Option<&str> {
        self.failed.get().map(String::as_str)
    }

    /// Disable the plugin for the rest of the run.
    pub(crate) fn fail(&self, why: String) {
        if self.failed.set(why.clone()).is_ok() {
            log::warn!("plugin {} failed: {why}", self.id);
        }
    }

    /// The reason of the calling thread's last failure in the plugin.
    pub(crate) fn last_error(&self, what: &str) -> String {
        let why = self
            .table
            .last_error
            // SAFETY: the plugin's function; the string is freed with its
            // own `free_str`.
            .map(|f| unsafe { f() })
            .filter(|p| !p.is_null())
            .map(|p| {
                let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
                self.free(p);
                s
            });
        match why {
            Some(w) => format!("{what}: {w}"),
            None => format!("{what} failed"),
        }
    }

    pub(crate) fn free(&self, p: *mut c_char) {
        if let Some(f) = self.table.free_str {
            // SAFETY: a string the plugin returned, freed once.
            unsafe { f(p) }
        }
    }

    /// Take a string the plugin returned: copied and freed; NULL is a
    /// failure (`what` names the call).
    pub(crate) fn take_str(&self, p: *mut c_char, what: &str) -> Result<String, String> {
        if p.is_null() {
            return Err(self.last_error(what));
        }
        // SAFETY: a NUL-terminated string the plugin returned.
        let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
        self.free(p);
        Ok(s)
    }

    fn json_arg(v: &impl serde::Serialize) -> CString {
        CString::new(serde_json::to_string(v).unwrap_or_default()).unwrap_or_default()
    }

    fn call_facts(&self, settings: &Settings) -> Result<Facts, String> {
        let arg = Self::json_arg(settings);
        let f = self.table.facts.ok_or("no facts")?;
        // SAFETY: the plugin's function with a borrowed string.
        let s = self.take_str(unsafe { f(arg.as_ptr()) }, "facts")?;
        serde_json::from_str(&s).map_err(|e| format!("facts: {e}"))
    }

    /// The facts for `settings` (cached: the UI asks every frame).
    pub fn facts(&self, settings: &Settings) -> Facts {
        let key = serde_json::to_string(settings).unwrap_or_default();
        if let Some(f) = self.facts.lock().ok().and_then(|m| m.get(&key).cloned()) {
            return f;
        }
        let f = match self.failure() {
            Some(_) => None,
            None => match self.call_facts(settings) {
                Ok(f) => Some(f),
                Err(why) => {
                    self.fail(why);
                    None
                }
            },
        };
        let f = f.unwrap_or_else(|| Facts {
            bandwidth_hz: 3000.0,
            snap_hz: 0,
            mode_label: self.id.to_string(),
            summary: self.id.to_string(),
            min_baseband_hz: 48_000.0,
            native_always_on: false,
        });
        if let Ok(mut m) = self.facts.lock() {
            if m.len() > 64 {
                m.clear();
            }
            m.insert(key, f.clone());
        }
        f
    }

    /// The plugin's plan for a VFO at `vfo_hz`.
    pub fn plan(
        &self,
        settings: &Settings,
        vfo_hz: f64,
        center_hz: f64,
        rate: f64,
    ) -> Result<Plan, String> {
        let arg = Self::json_arg(settings);
        let f = self.table.plan.ok_or("no plan")?;
        let band = rate * grant::SPAN_OF_RATE;
        // SAFETY: the plugin's function with a borrowed string.
        let p = unsafe { f(arg.as_ptr(), vfo_hz, center_hz, rate, band) };
        let s = self.take_str(p, "plan")?;
        serde_json::from_str(&s).map_err(|e| format!("plan: {e}"))
    }
}

impl VfoType for PluginType {
    fn id(&self) -> &'static str {
        self.id
    }

    fn availability(&self) -> Availability {
        match self.failure() {
            Some(why) => Availability::Unavailable(format!("plugin {} failed: {why}", self.id)),
            None => Availability::Ok,
        }
    }

    fn schema(&self, _: &Settings) -> Schema {
        self.schema.clone()
    }

    fn normalize(&self, settings: &mut Settings, changed: Option<&str>) {
        for (k, v) in self.schema.defaults() {
            settings.entry(k).or_insert(v);
        }
        if self.failure().is_some() {
            return;
        }
        let Some(f) = self.table.normalize else {
            return;
        };
        let arg = Self::json_arg(settings);
        let key = changed.and_then(|c| CString::new(c).ok());
        // SAFETY: the plugin's function with borrowed strings.
        let p = unsafe {
            f(
                arg.as_ptr(),
                key.as_ref().map_or(std::ptr::null(), |k| k.as_ptr()),
            )
        };
        match self.take_str(p, "normalize").and_then(|s| {
            serde_json::from_str::<Settings>(&s).map_err(|e| format!("normalize: {e}"))
        }) {
            Ok(s) => *settings = s,
            Err(why) => self.fail(why),
        }
    }

    fn native_output(&self) -> NativeOutput {
        match self.describe.native {
            Native::Audio => NativeOutput::Audio,
            _ => NativeOutput::Data,
        }
    }

    fn native_channels(&self, _: &Settings) -> u16 {
        // a stereo plugin records 2 channels, also while mono (ABI 1.1)
        if self.describe.stereo && self.describe.native == Native::Audio {
            2
        } else {
            1
        }
    }

    fn plays_audio(&self) -> bool {
        self.describe
            .plays_audio
            .unwrap_or(self.describe.native == Native::Audio)
    }

    fn native_always_on(&self) -> bool {
        self.facts(&self.defaults()).native_always_on
    }

    fn native_token(&self) -> &'static str {
        self.token
    }

    fn min_baseband_rate(&self, settings: &Settings) -> f64 {
        self.facts(settings).min_baseband_hz
    }

    fn bandwidth_hz(&self, settings: &Settings) -> f64 {
        self.facts(settings).bandwidth_hz
    }

    fn snap_hz(&self, settings: &Settings) -> u64 {
        self.facts(settings).snap_hz
    }

    fn mode_label(&self, settings: &Settings) -> String {
        self.facts(settings).mode_label
    }

    fn summary(&self, settings: &Settings) -> String {
        self.facts(settings).summary
    }

    fn build_processor(
        &self,
        settings: &Settings,
        source_rate_hz: f64,
        offset_hz: f64,
    ) -> Box<dyn VfoProcessor> {
        let get = |k| settings.get(k).and_then(serde_json::Value::as_f64);
        let center = get(super::hfdl::CENTER_HZ_KEY).unwrap_or(0.0);
        let vfo = get(super::hfdl::VFO_HZ_KEY).unwrap_or(center + offset_hz);
        // SAFETY: every PluginType is leaked by the loader (`loader::load`,
        // the only maker), so it lives for the rest of the run.
        let me: &'static PluginType = unsafe { &*(self as *const PluginType) };
        if self.failure().is_some() {
            return Box::new(processor::Silent);
        }
        match processor::PluginProcessor::new(me, settings, vfo, center, source_rate_hz) {
            Ok(p) => Box::new(p),
            Err(why) => {
                self.fail(why);
                Box::new(processor::Silent)
            }
        }
    }
}

static ENTRIES: OnceLock<Vec<Entry>> = OnceLock::new();

/// The plugin files of this run (read from the plugin folders once).
/// Unit tests of the crate see none (their registry is the built-ins').
pub fn entries() -> &'static [Entry] {
    ENTRIES.get_or_init(|| {
        if cfg!(test) {
            return Vec::new();
        }
        let builtin: Vec<&str> = super::builtin().iter().map(|t| t.id()).collect();
        loader::scan(&loader::default_plugin_dirs(), &builtin)
    })
}

/// Load the plugins of `dirs` instead of the plugin folders (tests and
/// `shellsdr plugin-run`); false when they were already read.
pub fn load_from(dirs: &[PathBuf]) -> bool {
    let builtin: Vec<&str> = super::builtin().iter().map(|t| t.id()).collect();
    ENTRIES.set(loader::scan(dirs, &builtin)).is_ok()
}

/// The loaded plugin types, in file order.
pub fn types() -> Vec<&'static PluginType> {
    entries()
        .iter()
        .filter_map(|e| e.state.as_ref().ok().copied())
        .collect()
}

/// The loaded plugin type `id`.
pub fn lookup(id: &str) -> Option<&'static PluginType> {
    types().into_iter().find(|t| t.id == id)
}

/// One line per plugin file for `--plugins` and Help: name, id, version,
/// author, file and state.
pub fn report_lines() -> Vec<String> {
    let mut out = Vec::new();
    for e in entries() {
        let who = if e.author.is_empty() {
            String::new()
        } else {
            format!(" by {}", e.author)
        };
        let id = if e.id.is_empty() { "?" } else { &e.id };
        out.push(format!("{id} {}{who}: {}", e.version, e.state_text()));
        if !e.name.is_empty() {
            out.push(format!("  {}", e.name));
        }
        out.push(format!("  {}", e.file.display()));
    }
    out
}
