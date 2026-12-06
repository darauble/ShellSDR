//! One RTTY VFO's text in the app (0.4.29): the lines of the Live view, the
//! receiver's last status and F2 Save. The messages and their files are
//! `rtty::messages` (0.4.31).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

/// Lines kept in memory (the oldest go first).
pub const MAX_LINES: usize = 50_000;

/// The receiver's state as the last status item gave it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Status {
    pub afc_hz: f32,
    pub snr_db: f32,
    pub sync: bool,
    /// When it came (Unix s; 0 = none yet).
    pub at: f64,
}

/// The text of one RTTY VFO.
#[derive(Debug, Default)]
pub struct Session {
    /// The text's lines; the last is the one being received.
    lines: VecDeque<String>,
    status: Status,
    /// Characters received (the Report counts them).
    pub chars: u64,
}

/// A file name not yet taken in `dir`: `stem.ext`, else `stem-2.ext`, ...
pub fn unique(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let mut p = dir.join(format!("{stem}.{ext}"));
    let mut n = 2;
    while p.exists() {
        p = dir.join(format!("{stem}-{n}.{ext}"));
        n += 1;
    }
    p
}

impl Session {
    pub fn new() -> Self {
        Self::default()
    }

    /// Text and status from the receiver.
    pub fn push(&mut self, text: &str, afc_hz: f32, snr_db: f32, sync: bool, now: f64) {
        self.status = Status {
            afc_hz,
            snr_db,
            sync,
            at: now,
        };
        if text.is_empty() {
            return;
        }
        self.chars += text.chars().filter(|c| *c != '\n').count() as u64;
        // the last line is the one being received
        for (i, part) in text.split('\n').enumerate() {
            if i > 0 || self.lines.is_empty() {
                self.lines.push_back(String::new());
            }
            if let Some(l) = self.lines.back_mut() {
                l.push_str(part);
            }
        }
        while self.lines.len() > MAX_LINES {
            self.lines.pop_front();
        }
    }

    pub fn lines(&self) -> &VecDeque<String> {
        &self.lines
    }

    pub fn status(&self) -> Status {
        self.status
    }

    pub fn clear(&mut self) {
        self.lines.clear();
    }

    /// F2: the text so far in `dir` as `stem.txt` with `header` on top.
    pub fn save(&self, dir: &Path, stem: &str, header: &str) -> Result<PathBuf, String> {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let path = unique(dir, stem, "txt");
        let mut text = format!("{header}\n\n");
        for l in &self.lines {
            text.push_str(l);
            text.push('\n');
        }
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &Session) -> Vec<&str> {
        s.lines().iter().map(String::as_str).collect()
    }

    #[test]
    fn text_in_pieces_makes_lines() {
        let mut s = Session::new();
        s.push("ZCZC 3", 1.0, 20.0, true, 10.0);
        s.push("88\nWEATHER", 1.0, 20.0, true, 11.0);
        s.push(" BULLETIN\n\nNNNN", 1.0, 20.0, true, 12.0);
        assert_eq!(lines(&s), vec!["ZCZC 388", "WEATHER BULLETIN", "", "NNNN"]);
        assert_eq!(s.chars, 28);
        s.push("", -3.0, 2.0, false, 13.0);
        assert_eq!(s.status().afc_hz, -3.0);
        assert_eq!(lines(&s).len(), 4, "a status item adds nothing");
    }

    #[test]
    fn save_writes_the_text_after_its_header() {
        let dir = std::env::temp_dir().join(format!("shellsdr-rtty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Session::new();
        s.push("BEFORE\nZCZC\nNNNN\n", 0.0, 20.0, true, 1.0);
        let saved = s.save(&dir, "saved", "head").unwrap();
        assert_eq!(
            std::fs::read_to_string(saved).unwrap(),
            "head\n\nBEFORE\nZCZC\nNNNN\n\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
