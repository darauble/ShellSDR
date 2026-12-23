//! Distinct things heard (spec 27): HFDL planes seen and ground stations
//! received, NAVTEX stations received (spec 34.7), ALE addresses and
//! channels heard (spec 60.7), WSJT calls and balloons (spec 71.6). A count of distinct
//! things is not a sum, so they are kept apart from the counters: one file per month,
//! `<profile>_seen_YYYY-MM.json`, each thing with a mask of the days of the
//! month it was heard on (bit 0 = the 1st). A day's count is the things
//! with its bit, a month's the things in its file, the lifetime's the
//! things in all of them.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use super::model::Moment;
use super::store::ReportFiles;

/// What is counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeenKind {
    /// HFDL aircraft heard (ICAO address, else registration).
    Aircraft,
    /// HFDL ground stations heard (their ID).
    Station,
    /// NAVTEX / SITOR-B stations heard (their name, 0.4.13).
    Navtex,
    /// 2G ALE addresses heard calling (0.6.0).
    AleStation,
    /// 2G ALE channels calls were heard on (kHz, 0.6.0).
    AleChannel,
    /// WSJT calls heard (0.6.24-b).
    WsjtStation,
    /// WSPR balloons heard (their call, else `?channel`, 0.6.24-b).
    WsjtBalloon,
}

impl SeenKind {
    pub const ALL: [SeenKind; 7] = [
        SeenKind::Aircraft,
        SeenKind::Station,
        SeenKind::Navtex,
        SeenKind::AleStation,
        SeenKind::AleChannel,
        SeenKind::WsjtStation,
        SeenKind::WsjtBalloon,
    ];

    /// What the Report's new and gone lines call them.
    pub fn label(self) -> &'static str {
        match self {
            SeenKind::Aircraft => "HFDL aircraft",
            SeenKind::Station => "HFDL ground stations",
            SeenKind::Navtex => "NAVTEX stations",
            SeenKind::AleStation => "ALE addresses",
            SeenKind::AleChannel => "ALE channels",
            SeenKind::WsjtStation => "WSJT calls",
            SeenKind::WsjtBalloon => "WSPR balloons",
        }
    }
}

/// A regular gone quiet (spec 61.2): heard on at least
/// [`REGULAR_MIN_DAYS`] of the [`REGULAR_WINDOW_DAYS`] days before the last
/// [`QUIET_DAYS`], and not in those.
pub const QUIET_DAYS: u32 = 7;
pub const REGULAR_WINDOW_DAYS: u32 = 30;
pub const REGULAR_MIN_DAYS: u32 = 5;

/// A day's newcomers (heard that day for the first time ever) and the
/// regulars gone quiet by then, each sorted.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct News {
    pub new: Vec<String>,
    pub gone: Vec<String>,
}

/// Up to `max` of `ids`, then how many more: `A, B, C and 3 more`.
pub fn some_of(ids: &[String], max: usize) -> String {
    let mut s = ids.iter().take(max).cloned().collect::<Vec<_>>().join(", ");
    if ids.len() > max {
        s += &format!(" and {} more", ids.len() - max);
    }
    s
}

/// The days of `YYYY-MM`.
fn days_in_month(month: &str) -> u32 {
    let y: i32 = month.get(..4).and_then(|s| s.parse().ok()).unwrap_or(2000);
    let m: u32 = month.get(5..7).and_then(|s| s.parse().ok()).unwrap_or(1);
    match m {
        4 | 6 | 9 | 11 => 30,
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        _ => 31,
    }
}

/// The month before `YYYY-MM`.
fn month_before(month: &str) -> String {
    let y: i32 = month.get(..4).and_then(|s| s.parse().ok()).unwrap_or(2000);
    let m: u32 = month.get(5..7).and_then(|s| s.parse().ok()).unwrap_or(1);
    if m <= 1 {
        format!("{:04}-12", y - 1)
    } else {
        format!("{y:04}-{:02}", m - 1)
    }
}

/// One month's file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SeenMonth {
    pub aircraft: BTreeMap<String, u32>,
    pub stations: BTreeMap<String, u32>,
    pub navtex: BTreeMap<String, u32>,
    pub ale_stations: BTreeMap<String, u32>,
    pub ale_channels: BTreeMap<String, u32>,
    pub wsjt_stations: BTreeMap<String, u32>,
    pub wsjt_balloons: BTreeMap<String, u32>,
}

impl SeenMonth {
    fn map(&self, kind: SeenKind) -> &BTreeMap<String, u32> {
        match kind {
            SeenKind::Aircraft => &self.aircraft,
            SeenKind::Station => &self.stations,
            SeenKind::Navtex => &self.navtex,
            SeenKind::AleStation => &self.ale_stations,
            SeenKind::AleChannel => &self.ale_channels,
            SeenKind::WsjtStation => &self.wsjt_stations,
            SeenKind::WsjtBalloon => &self.wsjt_balloons,
        }
    }

    fn map_mut(&mut self, kind: SeenKind) -> &mut BTreeMap<String, u32> {
        match kind {
            SeenKind::Aircraft => &mut self.aircraft,
            SeenKind::Station => &mut self.stations,
            SeenKind::Navtex => &mut self.navtex,
            SeenKind::AleStation => &mut self.ale_stations,
            SeenKind::AleChannel => &mut self.ale_channels,
            SeenKind::WsjtStation => &mut self.wsjt_stations,
            SeenKind::WsjtBalloon => &mut self.wsjt_balloons,
        }
    }

    /// Add `other`'s days to this month's.
    fn absorb(&mut self, other: &SeenMonth) {
        for kind in SeenKind::ALL {
            let m = self.map_mut(kind);
            for (id, days) in other.map(kind) {
                *m.entry(id.clone()).or_default() |= days;
            }
        }
    }
}

/// The day of the month of `2026-11-26` as a bit.
fn day_bit(day: &str) -> u32 {
    let d: u32 = day.get(8..10).and_then(|s| s.parse().ok()).unwrap_or(1);
    1 << (d.clamp(1, 31) - 1)
}

/// The current month in memory and the lifetime's things.
#[derive(Debug, Default)]
pub struct Seen {
    month: String,
    cur: SeenMonth,
    dirty: bool,
    lifetime: [HashSet<String>; 7],
    /// The things of the months before `month` (newcomers are not in it).
    before: [HashSet<String>; 7],
    /// The month before `month`, if it was the last one with a file (the
    /// regulars' window reaches back into it).
    prev: SeenMonth,
}

fn slot(kind: SeenKind) -> usize {
    match kind {
        SeenKind::Aircraft => 0,
        SeenKind::Station => 1,
        SeenKind::Navtex => 2,
        SeenKind::AleStation => 3,
        SeenKind::AleChannel => 4,
        SeenKind::WsjtStation => 5,
        SeenKind::WsjtBalloon => 6,
    }
}

impl Seen {
    /// Read every month of the profile (the lifetime) and `month`.
    pub fn open(files: &ReportFiles, month: &str) -> Self {
        let mut s = Self::default();
        let prev = month_before(month);
        for m in files.seen_months() {
            if let Ok(Some(f)) = files.load_seen(&m) {
                s.learn(&f);
                if m.as_str() < month {
                    for kind in SeenKind::ALL {
                        s.before[slot(kind)].extend(f.map(kind).keys().cloned());
                    }
                }
                if m == prev {
                    s.prev = f.clone();
                }
                if m == month {
                    s.cur = f;
                }
            }
        }
        s.month = month.to_string();
        s
    }

    fn learn(&mut self, f: &SeenMonth) {
        for kind in SeenKind::ALL {
            self.lifetime[slot(kind)].extend(f.map(kind).keys().cloned());
        }
    }

    /// `id` heard at `at`; whether it was new for that day.
    pub fn mark(&mut self, files: &ReportFiles, at: &Moment, kind: SeenKind, id: &str) -> bool {
        if at.month != self.month {
            // a new month: the old one to its file, then the new one's
            // (and the months before it) read again
            let _ = self.save(files);
            *self = Self::open(files, &at.month);
        }
        let bit = day_bit(&at.day);
        let days = self.cur.map_mut(kind).entry(id.to_string()).or_default();
        if *days & bit != 0 {
            return false;
        }
        *days |= bit;
        self.dirty = true;
        self.lifetime[slot(kind)].insert(id.to_string());
        true
    }

    /// Things heard on `day` (of the current month).
    pub fn day_count(&self, kind: SeenKind, day: &str) -> u64 {
        let bit = day_bit(day);
        self.cur
            .map(kind)
            .values()
            .filter(|d| *d & bit != 0)
            .count() as u64
    }

    /// The month kept in memory (`YYYY-MM`).
    pub fn month(&self) -> &str {
        &self.month
    }

    /// `day`'s newcomers and the regulars gone quiet by then (`day` of the
    /// current month; another gives nothing). Nobody is new on the first
    /// day anything of the kind was heard.
    pub fn news(&self, kind: SeenKind, day: &str) -> News {
        if !day.starts_with(&self.month) || self.month.is_empty() {
            return News::default();
        }
        let bit = day_bit(day);
        let d = bit.trailing_zeros() + 1;
        let cur = self.cur.map(kind);
        let before = &self.before[slot(kind)];
        let history = !before.is_empty() || cur.values().any(|m| m & (bit - 1) != 0);
        let mut new: Vec<String> = if history {
            cur.iter()
                .filter(|(id, m)| *m & (bit | (bit - 1)) == bit && !before.contains(*id))
                .map(|(id, _)| id.clone())
                .collect()
        } else {
            Vec::new()
        };
        new.sort();
        // days ago: day j of this month is d - j, of the month before
        // d + (its length - j)
        let plen = days_in_month(&month_before(&self.month));
        let prev = self.prev.map(kind);
        let ago_bits = |m: u32, off: u32, len: u32| {
            (1..=len)
                .filter(move |j| m & (1 << (j - 1)) != 0)
                .map(move |j| off + len - j)
        };
        let mut gone: Vec<String> = cur
            .keys()
            .chain(prev.keys())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .filter(|id| {
                let here = cur.get(*id).copied().unwrap_or(0) & (bit | (bit - 1));
                let there = prev.get(*id).copied().unwrap_or(0);
                let agos: Vec<u32> = ago_bits(here, 0, d)
                    .chain(ago_bits(there, d, plen))
                    .collect();
                let quiet = agos.iter().all(|&a| a >= QUIET_DAYS);
                let days = agos
                    .iter()
                    .filter(|&&a| a < QUIET_DAYS + REGULAR_WINDOW_DAYS)
                    .count() as u32;
                quiet && days >= REGULAR_MIN_DAYS
            })
            .cloned()
            .collect();
        gone.sort();
        News { new, gone }
    }

    pub fn month_count(&self, kind: SeenKind) -> u64 {
        self.cur.map(kind).len() as u64
    }

    pub fn lifetime_count(&self, kind: SeenKind) -> u64 {
        self.lifetime[slot(kind)].len() as u64
    }

    /// Write the month when it changed, merged with what its file holds
    /// (another instance, or what was written before the folder failed).
    pub fn save(&mut self, files: &ReportFiles) -> Result<(), String> {
        if !self.dirty || self.month.is_empty() {
            return Ok(());
        }
        if let Some(disk) = files.load_seen(&self.month)? {
            self.cur.absorb(&disk);
            self.learn(&disk);
        }
        files.save_seen(&self.month, &self.cur)?;
        self.dirty = false;
        Ok(())
    }

    /// Forget the lifetime and read it again (after months were deleted
    /// or the folder changed).
    pub fn reopen(&mut self, files: &ReportFiles) {
        let _ = self.save(files);
        let month = std::mem::take(&mut self.month);
        *self = Self::open(files, &month);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: &str) -> Moment {
        Moment {
            day: day.to_string(),
            month: day[..7].to_string(),
            hour: 12,
        }
    }

    fn tmp(name: &str) -> ReportFiles {
        let d = std::env::temp_dir().join(format!("shellsdr-seen-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        ReportFiles::new(d, "p")
    }

    #[test]
    fn days_months_and_the_lifetime_count_each_thing_once() {
        let files = tmp("count");
        let mut s = Seen::open(&files, "2026-11");
        let (a, st) = (SeenKind::Aircraft, SeenKind::Station);
        assert!(s.mark(&files, &at("2026-11-25"), a, "A1B2C3"));
        assert!(!s.mark(&files, &at("2026-11-25"), a, "A1B2C3"));
        assert!(s.mark(&files, &at("2026-11-26"), a, "A1B2C3"));
        assert!(s.mark(&files, &at("2026-11-26"), a, "4CA123"));
        assert!(s.mark(&files, &at("2026-11-26"), st, "7"));
        assert_eq!(s.day_count(a, "2026-11-25"), 1);
        assert_eq!(s.day_count(a, "2026-11-26"), 2);
        assert_eq!(s.month_count(a), 2);
        assert_eq!(s.month_count(st), 1);
        // a new month: its own file; the lifetime keeps both
        assert!(s.mark(&files, &at("2026-12-01"), a, "A1B2C3"));
        assert!(s.mark(&files, &at("2026-12-01"), a, "ABCDEF"));
        assert_eq!(s.month_count(a), 2);
        assert_eq!(s.lifetime_count(a), 3);
        s.save(&files).unwrap();
        // read back
        let s2 = Seen::open(&files, "2026-12");
        assert_eq!(s2.lifetime_count(a), 3);
        assert_eq!(s2.month_count(a), 2);
        assert_eq!(s2.day_count(a, "2026-12-01"), 2);
        let nov = files.load_seen("2026-11").unwrap().unwrap();
        assert_eq!(nov.aircraft["A1B2C3"], (1 << 24) | (1 << 25));
        let _ = std::fs::remove_dir_all(&files.dir);
    }

    #[test]
    fn newcomers_are_heard_for_the_first_time_and_regulars_gone_are_quiet_a_week() {
        let files = tmp("news");
        let w = SeenKind::WsjtStation;
        let days = |r: std::ops::RangeInclusive<u32>| r.fold(0u32, |m, d| m | 1 << (d - 1));
        let mut nov = SeenMonth::default();
        let m = &mut nov.wsjt_stations;
        m.insert("REG".into(), days(1..=20));
        m.insert("BUSY".into(), days(1..=30));
        m.insert("RARE".into(), days(10..=11));
        files.save_seen("2026-11", &nov).unwrap();
        let mut s = Seen::open(&files, "2026-12");
        for (day, id) in [
            ("2026-12-01", "EARLY"),
            ("2026-12-02", "BUSY"),
            ("2026-12-03", "EARLY"),
            ("2026-12-03", "NEWBIE"),
            ("2026-12-03", "BUSY"),
        ] {
            s.mark(&files, &at(day), w, id);
        }
        let n = s.news(w, "2026-12-03");
        assert_eq!(
            n.new,
            ["NEWBIE"],
            "EARLY was new on the 1st, BUSY in November"
        );
        assert_eq!(
            n.gone,
            ["REG"],
            "BUSY was heard yesterday, RARE on two days only"
        );
        assert_eq!(s.news(w, "2026-12-01").new, ["EARLY"]);
        assert_eq!(
            s.news(w, "2026-11-30"),
            News::default(),
            "not the month in memory"
        );
        assert_eq!(
            some_of(&["A".into(), "B".into(), "C".into()], 2),
            "A, B and 1 more"
        );
        // the first day anything was heard: nobody is new
        let fresh = tmp("news-first");
        let mut f = Seen::open(&fresh, "2026-12");
        f.mark(&fresh, &at("2026-12-03"), w, "DL1ABC");
        assert!(f.news(w, "2026-12-03").new.is_empty());
        f.mark(&fresh, &at("2026-12-04"), w, "LY2BOS");
        assert_eq!(f.news(w, "2026-12-04").new, ["LY2BOS"]);
        let _ = std::fs::remove_dir_all(&files.dir);
        let _ = std::fs::remove_dir_all(&fresh.dir);
    }

    #[test]
    fn saving_merges_with_the_file() {
        let files = tmp("merge");
        let mut one = Seen::open(&files, "2026-11");
        let mut two = Seen::open(&files, "2026-11");
        one.mark(&files, &at("2026-11-26"), SeenKind::Aircraft, "AAAAAA");
        two.mark(&files, &at("2026-11-26"), SeenKind::Aircraft, "BBBBBB");
        one.save(&files).unwrap();
        two.save(&files).unwrap();
        let f = files.load_seen("2026-11").unwrap().unwrap();
        assert_eq!(f.aircraft.len(), 2);
        assert_eq!(two.month_count(SeenKind::Aircraft), 2);
        let _ = std::fs::remove_dir_all(&files.dir);
    }
}
