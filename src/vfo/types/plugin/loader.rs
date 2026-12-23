//! Finding and loading plugins (spec 47.5): the folders, the ABI check, the
//! id check; each file found becomes an [`Entry`], loaded or with the
//! reason it is not.

use std::ffi::CStr;
use std::path::{Path, PathBuf};

use shellsdr_plugin::Describe;
use shellsdr_plugin::ffi::{ABI_MAJOR, ABI_MINOR, ENTRY_SYMBOL, EntryFn, ssdr_plugin};

use super::PluginType;
use crate::vfo::types::schema::{Field, Schema};

/// The plugin folders, in order: `plugins/` in `$SHELLSDR_LIB_DIR`, beside
/// the executable's library folder, in the user's `~/.local/lib/shellsdr`,
/// then the system's.
pub fn plugin_dirs(
    env_dir: Option<&Path>,
    exe: Option<&Path>,
    home: Option<&Path>,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(d) = env_dir.filter(|d| !d.as_os_str().is_empty()) {
        dirs.push(d.join("plugins"));
    }
    if let Some(bin_dir) = exe.and_then(Path::parent) {
        dirs.push(
            bin_dir
                .join("..")
                .join("lib")
                .join("shellsdr")
                .join("plugins"),
        );
    }
    if let Some(h) = home {
        dirs.push(
            h.join(".local")
                .join("lib")
                .join("shellsdr")
                .join("plugins"),
        );
    }
    dirs.push(PathBuf::from("/usr/local/lib/shellsdr/plugins"));
    dirs.push(PathBuf::from("/usr/lib/shellsdr/plugins"));
    dirs
}

/// The plugin folders on Windows (0.6.4-b), in order: `plugins\` in
/// `%SHELLSDR_LIB_DIR%`, beside the executable (`<exe folder>\plugins`, as
/// the other DLLs sit beside it), then the user's `%APPDATA%\ShellSDR\plugins`.
pub fn plugin_dirs_windows(
    env_dir: Option<&Path>,
    exe: Option<&Path>,
    appdata: Option<&Path>,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(d) = env_dir.filter(|d| !d.as_os_str().is_empty()) {
        dirs.push(d.join("plugins"));
    }
    if let Some(bin_dir) = exe.and_then(Path::parent) {
        dirs.push(bin_dir.join("plugins"));
    }
    if let Some(a) = appdata.filter(|d| !d.as_os_str().is_empty()) {
        dirs.push(a.join("ShellSDR").join("plugins"));
    }
    dirs
}

/// The plugin folders of this process.
pub fn default_plugin_dirs() -> Vec<PathBuf> {
    let env = std::env::var_os(crate::vfo::types::libs::LIB_DIR_ENV).map(PathBuf::from);
    let exe = std::env::current_exe().ok();
    if cfg!(windows) {
        let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
        return plugin_dirs_windows(env.as_deref(), exe.as_deref(), appdata.as_deref());
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    plugin_dirs(env.as_deref(), exe.as_deref(), home.as_deref())
}

/// One plugin file and what became of it.
pub struct Entry {
    pub file: PathBuf,
    /// Its type id (empty when it could not be read).
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    /// Loaded, or why not.
    pub state: Result<&'static PluginType, String>,
}

impl Entry {
    /// "loaded", or the reason.
    pub fn state_text(&self) -> String {
        match &self.state {
            Ok(t) => match t.failure() {
                Some(why) => format!("failed: {why}"),
                None => "loaded".into(),
            },
            Err(why) => why.clone(),
        }
    }
}

/// Library files in `dir`, sorted by name.
fn libraries_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = rd
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some(std::env::consts::DLL_EXTENSION))
        .collect();
    v.sort();
    v
}

/// Load every plugin in `dirs`. `taken`: the built-in type ids. Files that
/// do not export `shellsdr_plugin_v1` are not plugins and are left out.
pub fn scan(dirs: &[PathBuf], taken: &[&str]) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for dir in dirs {
        for file in libraries_in(dir) {
            if let Some(e) = load(&file, taken, &out) {
                if let Err(why) = &e.state {
                    log::warn!("plugin {}: {why}", file.display());
                }
                out.push(e);
            }
        }
    }
    out
}

fn str_of(p: *const std::ffi::c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated string of the loaded plugin's table.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

/// Load one file; None when it is not a plugin.
pub fn load(file: &Path, taken: &[&str], earlier: &[Entry]) -> Option<Entry> {
    // SAFETY: loading runs the library's initializers; plugins are native
    // code the user installed into a plugin folder (spec 47.5).
    let lib = match unsafe { libloading::Library::new(file) } {
        Ok(l) => l,
        Err(e) => {
            return Some(Entry {
                file: file.to_path_buf(),
                id: String::new(),
                name: String::new(),
                version: String::new(),
                author: String::new(),
                state: Err(format!("cannot load: {e}")),
            });
        }
    };
    // SAFETY: the symbol's type is the interface's entry point.
    let entry: EntryFn = match unsafe { lib.get::<EntryFn>(ENTRY_SYMBOL) } {
        Ok(f) => *f,
        Err(_) => return None,
    };
    // SAFETY: the entry point takes nothing and returns the static table.
    let table: *const ssdr_plugin = unsafe { entry() };
    let mut e = Entry {
        file: file.to_path_buf(),
        id: String::new(),
        name: String::new(),
        version: String::new(),
        author: String::new(),
        state: Err(String::new()),
    };
    if table.is_null() {
        e.state = Err("its entry point gave no table".into());
        return Some(e);
    }
    // SAFETY: the table lives as long as the library, which is kept below.
    let t: &'static ssdr_plugin = unsafe { &*table };
    if t.abi_major != ABI_MAJOR || t.abi_minor > ABI_MINOR {
        e.state = Err(format!(
            "built for plugin ABI {}.{}, this ShellSDR has {ABI_MAJOR}.{ABI_MINOR}",
            t.abi_major, t.abi_minor
        ));
        return Some(e);
    }
    e.id = str_of(t.id);
    let describe = str_of(t.describe);
    let d: Describe = match serde_json::from_str(&describe) {
        Ok(d) => d,
        Err(err) => {
            e.state = Err(format!("its description is not valid: {err}"));
            return Some(e);
        }
    };
    e.name = d.name.clone();
    e.version = d.version.clone();
    e.author = d.author.clone();
    if e.id.is_empty() {
        e.state = Err("it has no type id".into());
        return Some(e);
    }
    if taken.contains(&e.id.as_str()) {
        e.state = Err(format!("type id {} is a built-in type's", e.id));
        return Some(e);
    }
    if let Some(first) = earlier.iter().find(|x| x.id == e.id && x.state.is_ok()) {
        e.state = Err(format!(
            "type id {} is taken by {}",
            e.id,
            first.file.display()
        ));
        return Some(e);
    }
    let missing: Vec<&str> = [
        ("normalize", t.normalize.is_none()),
        ("facts", t.facts.is_none()),
        ("plan", t.plan.is_none()),
        ("proc_create", t.proc_create.is_none()),
        ("proc_process", t.proc_process.is_none()),
        ("proc_meters", t.proc_meters.is_none()),
        ("proc_finish", t.proc_finish.is_none()),
        ("proc_destroy", t.proc_destroy.is_none()),
        ("free_str", t.free_str.is_none()),
    ]
    .into_iter()
    .filter_map(|(n, none)| none.then_some(n))
    .collect();
    if !missing.is_empty() {
        e.state = Err(format!("it lacks {}", missing.join(", ")));
        return Some(e);
    }
    let fields: Result<Vec<Field>, _> = d
        .schema
        .iter()
        .map(|f| serde_json::from_value(f.clone()))
        .collect();
    let schema = match fields {
        Ok(fields) => Schema {
            vfo_type: e.id.clone(),
            fields,
        },
        Err(err) => {
            e.state = Err(format!("its settings schema is not valid: {err}"));
            return Some(e);
        }
    };
    let ty = PluginType::new(e.id.clone(), file.to_path_buf(), d, schema, t, lib);
    e.state = Ok(Box::leak(Box::new(ty)));
    Some(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folders_are_env_exe_home_then_system_each_plugins() {
        let d = plugin_dirs(
            Some(Path::new("/opt/x")),
            Some(Path::new("/usr/local/bin/shellsdr")),
            Some(Path::new("/home/u")),
        );
        assert_eq!(
            d,
            [
                PathBuf::from("/opt/x/plugins"),
                PathBuf::from("/usr/local/bin/../lib/shellsdr/plugins"),
                PathBuf::from("/home/u/.local/lib/shellsdr/plugins"),
                PathBuf::from("/usr/local/lib/shellsdr/plugins"),
                PathBuf::from("/usr/lib/shellsdr/plugins"),
            ]
        );
        assert_eq!(plugin_dirs(Some(Path::new("")), None, None).len(), 2);
    }

    #[test]
    fn on_windows_the_folders_are_env_beside_the_exe_then_appdata() {
        let d = plugin_dirs_windows(
            Some(Path::new("D:/libs")),
            Some(Path::new("C:/Programs/ShellSDR/shellsdr.exe")),
            Some(Path::new("C:/Users/u/AppData/Roaming")),
        );
        assert_eq!(
            d,
            [
                PathBuf::from("D:/libs/plugins"),
                PathBuf::from("C:/Programs/ShellSDR/plugins"),
                PathBuf::from("C:/Users/u/AppData/Roaming/ShellSDR/plugins"),
            ]
        );
        assert!(plugin_dirs_windows(None, None, None).is_empty());
    }

    #[test]
    fn a_folder_of_non_plugins_gives_nothing_and_a_bad_file_a_reason() {
        let dir = std::env::temp_dir().join(format!("shellsdr-plugins-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("readme.txt"), b"x").unwrap();
        let bad = dir.join(format!("libbad.{}", std::env::consts::DLL_EXTENSION));
        std::fs::write(&bad, b"not a library").unwrap();
        let found = scan(std::slice::from_ref(&dir), &[]);
        assert_eq!(found.len(), 1);
        assert!(
            found[0].state_text().starts_with("cannot load"),
            "{}",
            found[0].state_text()
        );
        let _ = std::fs::remove_file(&bad);
        let _ = std::fs::remove_file(dir.join("readme.txt"));
        let _ = std::fs::remove_dir(&dir);
        assert!(scan(&[PathBuf::from("/nonexistent/x")], &[]).is_empty());
    }
}
