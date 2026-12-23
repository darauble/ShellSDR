//! What a receiver has open (the live text not yet a message: a free text
//! run, a message before its `NNNN`), kept in a file beside the day files
//! against a crash or a kill (DSQrust 0.5.20, ShellSDR 0.6.38-b). The file
//! holds the open units as the day file's lines would; it is written at
//! most every [`EVERY_S`] seconds while they change, removed when they are
//! closed as usual, and what a program that ended without closing them
//! left in it is taken in at the next start.

use std::path::{Path, PathBuf};

/// How often the file is written while what is open changes (s).
pub const EVERY_S: i64 = 5;

/// The open units of one log, kept on disk.
#[derive(Debug, Default)]
pub struct Held {
    path: PathBuf,
    lines: Vec<String>,
    dirty: bool,
    written: i64,
}

impl Held {
    /// The file `name` in `dir`.
    pub fn new(dir: &Path, name: &str) -> Self {
        Self {
            path: dir.join(name),
            ..Self::default()
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What is open now, as day file lines (none: nothing open).
    pub fn set(&mut self, lines: Vec<String>) {
        if lines != self.lines {
            self.lines = lines;
            self.dirty = true;
        }
    }

    /// Write the file when it changed and its time came (`now`, UTC s);
    /// an error is the caller's to tell.
    pub fn tick(&mut self, now: i64) -> Result<(), String> {
        if !self.dirty || now - self.written < EVERY_S {
            return Ok(());
        }
        self.written = now;
        self.dirty = false;
        if self.lines.is_empty() {
            return self.clear();
        }
        if let Some(d) = self.path.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let tmp = self.path.with_extension("tmp");
        let mut body = self.lines.join("\n");
        body.push('\n');
        std::fs::write(&tmp, body).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &self.path).map_err(|e| format!("{}: {e}", self.path.display()))
    }

    /// Everything open was closed as usual: no file.
    pub fn clear(&mut self) -> Result<(), String> {
        self.lines.clear();
        self.dirty = false;
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("{}: {e}", self.path.display())),
        }
    }

    /// The lines a program that ended without closing them left, the file
    /// removed (taken in once).
    pub fn take_left(&mut self) -> Vec<String> {
        let Ok(text) = std::fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        let _ = std::fs::remove_file(&self.path);
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_open_is_kept_and_taken_back_once() {
        let dir = std::env::temp_dir().join(format!("navtex-held-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut h = Held::new(&dir, ".open.ndjson");
        h.set(vec!["{\"a\":1}".into()]);
        h.tick(100).unwrap();
        assert!(h.path().exists());
        // changed again within EVERY_S: not yet written
        h.set(vec!["{\"a\":2}".into()]);
        h.tick(102).unwrap();
        assert_eq!(std::fs::read_to_string(h.path()).unwrap(), "{\"a\":1}\n");
        h.tick(105).unwrap();
        assert_eq!(std::fs::read_to_string(h.path()).unwrap(), "{\"a\":2}\n");
        // the program died: the next one takes it in, once
        let mut next = Held::new(&dir, ".open.ndjson");
        assert_eq!(next.take_left(), vec!["{\"a\":2}".to_string()]);
        assert!(next.take_left().is_empty());
        // closed as usual: no file
        h.set(vec!["x".into()]);
        h.tick(200).unwrap();
        h.clear().unwrap();
        assert!(!h.path().exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
