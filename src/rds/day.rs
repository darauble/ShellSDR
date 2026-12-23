//! The RDS day file and its Regulars (0.6.9-b, SPECIFICATION 65.8): each
//! station identified (PI and name) on a frequency is a line of
//! `<recordings>/rds/YYYY-MM-DD.ndjson` (the local date), at most one per
//! station and frequency in 10 minutes, and one whenever its name changes.
//! A Regulars row is a station code on a frequency (`5201/102.6`).

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::decoder::pty_name;
use crate::regulars::Sighting;

/// A station and frequency is written again after this (s).
pub const AGAIN_S: f64 = 600.0;

/// The service's name in the summary files.
pub const SERVICE: &str = "rds";

/// One line of the day file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DayLine {
    pub v: u32,
    pub mode: String,
    /// UTC, ISO 8601.
    pub utc: String,
    /// The local offset then (s).
    pub off: i32,
    pub khz: f64,
    /// The station code, 4 hex digits.
    pub pi: String,
    pub ps: String,
    pub pty: u8,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ecc: String,
    /// The share of good blocks (0..1).
    pub q: f32,
    /// `listen` or `scan`.
    pub how: String,
}

/// The folder of the RDS day files in a recordings folder.
pub fn dir_of(rec_dir: &Path) -> PathBuf {
    rec_dir.join("rds")
}

/// The Regulars key of a station on a frequency: `5201/102.6`.
pub fn key(pi: &str, khz: f64) -> String {
    format!(
        "{pi}/{}",
        crate::rds::scan::mhz_short((khz * 1000.0).round() as u64)
    )
}

/// What a day-file line counts.
pub fn sightings(line: &str) -> Vec<Sighting> {
    let Ok(l) = serde_json::from_str::<DayLine>(line) else {
        return Vec::new();
    };
    let Some(utc) = crate::dsc::time::parse_iso_utc(&l.utc) else {
        return Vec::new();
    };
    if l.mode != SERVICE || l.pi.is_empty() || l.khz <= 0.0 {
        return Vec::new();
    }
    let mut tags = vec![format!("how:{}", l.how)];
    if !l.ps.trim().is_empty() {
        tags.push(format!("name:{}", l.ps.trim()));
    }
    tags.push(format!("type:{}", pty_name(l.pty)));
    if !l.ecc.is_empty() {
        tags.push(format!("ecc:{}", l.ecc));
    }
    vec![Sighting {
        key: key(&l.pi, l.khz),
        utc,
        offset: l.off,
        khz: Some(l.khz),
        pos: None,
        tags,
    }]
}

/// What was written last per station and frequency: when, and the name.
#[derive(Debug, Clone, Default)]
pub struct Seen {
    last: HashMap<(u16, u64), (f64, String)>,
}

impl Seen {
    /// Whether a line for `pi` on `freq_hz` named `ps` is due at `t`;
    /// noted as written when it is.
    pub fn due(&mut self, pi: u16, freq_hz: u64, ps: &str, t: f64) -> bool {
        let k = (pi, super::log::key_of(freq_hz));
        let due = self
            .last
            .get(&k)
            .is_none_or(|(at, name)| name != ps || t - at >= AGAIN_S || t < *at);
        if due {
            self.last.insert(k, (t, ps.to_string()));
        }
        due
    }
}

/// Append a line to its day's file in `dir`.
pub fn append(dir: &Path, line: &DayLine, utc: i64) -> Result<PathBuf, String> {
    let date = crate::dsc::time::local_date(utc, line.off);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = crate::regulars::day_file_path(dir, &date);
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| e.to_string())?;
    let mut s = serde_json::to_string(line).map_err(|e| e.to_string())?;
    s.push('\n');
    f.write_all(s.as_bytes()).map_err(|e| e.to_string())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_a_station_on_a_frequency() {
        let line = DayLine {
            v: 1,
            mode: "rds".into(),
            utc: "2026-12-11T12:40:00Z".into(),
            off: 7200,
            khz: 102_600.0,
            pi: "5201".into(),
            ps: "LRT".into(),
            pty: 1,
            ecc: "E2".into(),
            q: 0.97,
            how: "scan".into(),
        };
        let json = serde_json::to_string(&line).unwrap();
        let s = sightings(&json);
        assert_eq!(s.len(), 1, "{json}");
        assert_eq!(s[0].key, "5201/102.6");
        assert_eq!((s[0].offset, s[0].khz), (7200, Some(102_600.0)));
        for t in ["how:scan", "name:LRT", "type:News", "ecc:E2"] {
            assert!(s[0].tags.contains(&t.to_string()), "{t}");
        }
        assert_eq!(key("CA01", 66_440.0), "CA01/66.44");
        assert!(sightings(r#"{"v":1,"mode":"rtty","utc":"2026-12-11T12:40:00Z"}"#).is_empty());
    }

    #[test]
    fn a_station_is_written_again_after_ten_minutes_or_a_new_name() {
        let mut s = Seen::default();
        let t = 1_797_000_000.0;
        assert!(s.due(0x5201, 102_600_000, "LRT", t));
        assert!(!s.due(0x5201, 102_600_000, "LRT", t + 60.0));
        assert!(
            s.due(0x5201, 99_700_000, "LRT", t + 60.0),
            "another frequency"
        );
        assert!(s.due(0x5201, 102_600_000, "LRT KL", t + 70.0), "a new name");
        assert!(!s.due(0x5201, 102_600_000, "LRT KL", t + 600.0));
        assert!(s.due(0x5201, 102_600_000, "LRT KL", t + 70.0 + AGAIN_S));
    }

    #[test]
    fn lines_are_counted_as_regulars() {
        let dir = std::env::temp_dir().join(format!("shellsdr-rds-day-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let utc = 1_796_992_800; // 2026-12-11T12:40:00Z
        for (pi, khz) in [("5201", 102_600.0), ("5201", 102_600.0), ("6203", 99_700.0)] {
            let l = DayLine {
                v: 1,
                mode: "rds".into(),
                utc: crate::dsc::time::iso_utc(utc),
                off: 7200,
                khz,
                pi: pi.into(),
                ps: "X".into(),
                pty: 0,
                ecc: String::new(),
                q: 1.0,
                how: "listen".into(),
            };
            append(&dir, &l, utc).unwrap();
        }
        let sum = crate::regulars::summary_of_day(&dir, SERVICE, "2026-12-11", false, sightings);
        assert_eq!(sum.ids.len(), 2);
        assert_eq!(sum.ids["5201/102.6"].n, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
