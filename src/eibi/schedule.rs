//! The schedule grouped: one entry per station on a frequency (frequency,
//! country, station), its lines as slots; merged windows, on-air state,
//! lookup by frequency, search, distance (spec 54.2).

use std::collections::HashMap;
use std::ops::Range;

use super::parse::{Header, rows};
use super::readme::{Readme, Site};
use super::tuning::{self, Tuning};
use super::{Days, Strings, Sym, days_label, parse_days};
use crate::bookmarks::model::UtcNow;
#[cfg(test)]
use crate::vfo::model::Mode;

/// One schedule line of an entry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slot {
    /// `HHMM`, UTC; `end` below `start` past midnight, `0000-2400` all day.
    pub start: u16,
    pub end: u16,
    pub days: Days,
    pub lang: Sym,
    pub target: Sym,
    /// The site column (`k`, `/BEN-p`).
    pub site: Sym,
}

/// A station on a frequency.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub khz: f64,
    pub itu: Sym,
    pub station: Sym,
    pub slots: Vec<Slot>,
    /// How it is received: what its lines say (`USB` / `LSB` in Days,
    /// `-CW`, `-HF`, `-TS`), else inferred from its name and band
    /// (`tuning::infer`, spec 54.13).
    pub tuning: Tuning,
}

/// Whether an entry (or slot) airs now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum OnAir {
    No,
    /// Only by a slot whose days are not weekdays (`irr`, `alt`, a date).
    Maybe,
    Yes,
}

/// A merged airing window: `HHMM` start and end (end below start past
/// midnight), on `days`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    pub start: u16,
    pub end: u16,
    pub days: Days,
}

/// The schedule.
#[derive(Debug, Clone, Default)]
pub struct Schedule {
    pub strings: Strings,
    /// By frequency, then station.
    pub entries: Vec<Entry>,
    pub header: Header,
    /// Lines read, and lines that could not be.
    pub lines: usize,
    pub bad: usize,
}

fn minutes(hhmm: u16) -> u16 {
    (hhmm / 100) * 60 + hhmm % 100
}

fn hhmm(min: u16) -> u16 {
    (min / 60) * 100 + min % 60
}

impl Schedule {
    /// Group the lines of a schedule text (text or CSV).
    pub fn parse(text: &str) -> Self {
        let (header, rows, bad) = rows(text);
        let mut s = Schedule {
            header,
            lines: rows.len(),
            bad,
            ..Default::default()
        };
        let mut index: HashMap<(u64, Sym, Sym), usize> = HashMap::new();
        // what lines say of an entry's tuning; the special language of those that do not
        let mut marked: HashMap<usize, Tuning> = HashMap::new();
        let mut special: HashMap<usize, String> = HashMap::new();
        for r in &rows {
            let itu = s.strings.intern(r.itu);
            let station = s.strings.intern(r.station);
            let slot = Slot {
                start: r.start,
                end: r.end,
                days: parse_days(r.days, &mut s.strings),
                lang: s.strings.intern(r.lang),
                target: s.strings.intern(r.target),
                site: s.strings.intern(r.site),
            };
            let i = *index
                .entry((r.khz.to_bits(), itu, station))
                .or_insert_with(|| {
                    s.entries.push(Entry {
                        khz: r.khz,
                        itu,
                        station,
                        slots: Vec::new(),
                        tuning: Tuning::default(),
                    });
                    s.entries.len() - 1
                });
            let e = &mut s.entries[i];
            e.slots.push(slot);
            if let Some(t) = tuning::explicit(r.days, r.lang) {
                marked.insert(i, t);
            } else if r.lang.starts_with('-') {
                special.entry(i).or_insert_with(|| r.lang.to_string());
            }
        }
        for (i, e) in s.entries.iter_mut().enumerate() {
            e.tuning = marked.get(&i).copied().unwrap_or_else(|| {
                tuning::infer(
                    e.khz,
                    s.strings.get(e.station),
                    special.get(&i).map_or("", |l| l.as_str()),
                )
            });
        }
        let strings = &s.strings;
        s.entries.sort_by(|a, b| {
            a.khz
                .total_cmp(&b.khz)
                .then_with(|| strings.get(a.station).cmp(strings.get(b.station)))
        });
        for e in &mut s.entries {
            e.slots.sort_by_key(|sl| sl.start);
        }
        s
    }

    pub fn s(&self, sym: Sym) -> &str {
        self.strings.get(sym)
    }

    /// The entries within `tol_khz` of `khz` (indices into `entries`).
    pub fn near(&self, khz: f64, tol_khz: f64) -> Range<usize> {
        let a = self.entries.partition_point(|e| e.khz < khz - tol_khz);
        let b = self.entries.partition_point(|e| e.khz <= khz + tol_khz);
        a..b.max(a)
    }

    /// The entries between `lo_khz` and `hi_khz`.
    pub fn between(&self, lo_khz: f64, hi_khz: f64) -> Range<usize> {
        let a = self.entries.partition_point(|e| e.khz < lo_khz);
        let b = self.entries.partition_point(|e| e.khz <= hi_khz);
        a..b.max(a)
    }

    /// Entries whose station name contains `query`, case ignored (the
    /// module's Find, spec 54.11).
    pub fn find_name(&self, query: &str) -> Vec<usize> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        (0..self.entries.len())
            .filter(|&i| self.s(self.entries[i].station).to_lowercase().contains(&q))
            .collect()
    }

    /// Whether a slot of `e` is in a language whose code is `query` or
    /// whose README name contains it, case ignored (`query` lower-case).
    pub fn speaks(&self, e: &Entry, query: &str, readme: Option<&Readme>) -> bool {
        e.slots.iter().any(|sl| {
            let code = self.s(sl.lang);
            code.eq_ignore_ascii_case(query)
                || readme
                    .and_then(|r| r.languages.get(code))
                    .is_some_and(|n| n.to_lowercase().contains(query))
        })
    }

    /// Whether `slot` airs at `now`.
    pub fn slot_on_air(&self, slot: &Slot, now: UtcNow) -> OnAir {
        let (s, e, t) = (slot.start, slot.end, now.hhmm);
        let all_day = s == e || (s == 0 && e == 2400);
        let (inside, after_midnight) = if all_day {
            (true, false)
        } else if s < e {
            (s <= t && t < e, false)
        } else {
            (t >= s || t < e, t < e)
        };
        if !inside {
            return OnAir::No;
        }
        match slot.days {
            Days::Daily => OnAir::Yes,
            Days::Mask(m) => {
                // past midnight the slot began the day before
                let day = if after_midnight {
                    (now.weekday + 6) % 7
                } else {
                    now.weekday
                };
                if m & (1 << day) != 0 {
                    OnAir::Yes
                } else {
                    OnAir::No
                }
            }
            Days::Other(_) => OnAir::Maybe,
        }
    }

    /// Whether any slot of `e` airs at `now`.
    pub fn on_air(&self, e: &Entry, now: UtcNow) -> OnAir {
        e.slots
            .iter()
            .map(|sl| self.slot_on_air(sl, now))
            .max()
            .unwrap_or(OnAir::No)
    }

    /// The slots' times merged per days: adjacent and overlapping slots
    /// join, a window over midnight is one (`2055-1705`).
    pub fn windows(&self, e: &Entry) -> Vec<Window> {
        let mut groups: Vec<(Days, Vec<(u16, u16)>)> = Vec::new();
        for sl in &e.slots {
            let (s, t) = (minutes(sl.start), minutes(sl.end));
            let parts: &[(u16, u16)] = if s == t || (s == 0 && t == 1440) {
                &[(0, 1440)]
            } else if s < t {
                &[(s, t)]
            } else {
                &[(s, 1440), (0, t)]
            };
            match groups.iter_mut().find(|(d, _)| *d == sl.days) {
                Some((_, v)) => v.extend_from_slice(parts),
                None => groups.push((sl.days, parts.to_vec())),
            }
        }
        let mut out = Vec::new();
        for (days, mut v) in groups {
            v.sort();
            let mut merged: Vec<(u16, u16)> = Vec::new();
            for (s, t) in v {
                match merged.last_mut() {
                    Some(last) if s <= last.1 => last.1 = last.1.max(t),
                    _ => merged.push((s, t)),
                }
            }
            // over midnight: the last window runs into the first
            if merged.len() > 1 && merged[0].0 == 0 && merged.last().unwrap().1 == 1440 {
                let first = merged.remove(0);
                merged.last_mut().unwrap().1 = first.1;
            }
            for (s, t) in merged {
                out.push(Window {
                    start: hhmm(s),
                    end: if t == 1440 { 2400 } else { hhmm(t) },
                    days,
                });
            }
        }
        out.sort_by_key(|w| w.start);
        out
    }

    /// A window as `2055-1705 Mo-Fr`.
    pub fn window_label(&self, w: &Window) -> String {
        let days = self.days_text(w.days);
        let time = format!("{:04}-{:04}", w.start, w.end);
        if days.is_empty() {
            time
        } else {
            format!("{time} {days}")
        }
    }

    /// A window `offset_min` from UTC (local time): its times moved, its
    /// weekdays too when its start moves over midnight. All day stays.
    pub fn window_label_at(&self, w: &Window, offset_min: i32) -> String {
        if offset_min == 0 || (w.start == 0 && w.end == 2400) {
            return self.window_label(w);
        }
        let mins = |t: u16| i32::from(t / 100) * 60 + i32::from(t % 100);
        let hhmm = |m: i32| {
            let m = m.rem_euclid(1440);
            format!("{:02}{:02}", m / 60, m % 60)
        };
        let start = mins(w.start) + offset_min;
        let shift = start.div_euclid(1440);
        let days = match w.days {
            Days::Mask(m) if shift != 0 => {
                let r = shift.rem_euclid(7) as u32;
                Days::Mask((((u16::from(m) << r) | (u16::from(m) >> (7 - r))) & 0x7f) as u8)
            }
            d => d,
        };
        let d = self.days_text(days);
        let time = format!("{}-{}", hhmm(start), hhmm(mins(w.end) + offset_min));
        if d.is_empty() {
            time
        } else {
            format!("{time} {d}")
        }
    }

    /// [`Self::times`] `offset_min` from UTC.
    pub fn times_at(&self, e: &Entry, offset_min: i32) -> String {
        self.windows(e)
            .iter()
            .map(|w| self.window_label_at(w, offset_min))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Days as EiBi writes them (`Mo-Fr`, `irr`), empty for every day.
    pub fn days_text(&self, d: Days) -> String {
        match d {
            Days::Daily => String::new(),
            Days::Mask(m) => days_label(m),
            Days::Other(s) => self.s(s).to_string(),
        }
    }

    /// The entry's windows in one line: `2055-1705, 0000-0100 Sa`.
    pub fn times(&self, e: &Entry) -> String {
        self.windows(e)
            .iter()
            .map(|w| self.window_label(w))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Its distinct languages (`UR,A,HI`).
    pub fn languages(&self, e: &Entry) -> String {
        self.distinct(e, |sl| sl.lang)
    }

    /// Its distinct targets.
    pub fn targets(&self, e: &Entry) -> String {
        self.distinct(e, |sl| sl.target)
    }

    fn distinct(&self, e: &Entry, f: impl Fn(&Slot) -> Sym) -> String {
        let mut seen: Vec<Sym> = Vec::new();
        for sl in &e.slots {
            let s = f(sl);
            if !self.s(s).is_empty() && !seen.contains(&s) {
                seen.push(s);
            }
        }
        seen.iter()
            .map(|&s| self.s(s))
            .collect::<Vec<_>>()
            .join(",")
    }

    /// The site of a slot.
    pub fn site<'r>(&self, e: &Entry, sl: &Slot, readme: &'r Readme) -> Option<&'r Site> {
        readme.site(self.s(e.itu), self.s(sl.site))
    }

    /// The transmitter the distance is to: a site of a slot on air now,
    /// else of the first slot with a known site.
    pub fn site_now<'r>(&self, e: &Entry, readme: &'r Readme, now: UtcNow) -> Option<&'r Site> {
        let on: Vec<&Slot> = e
            .slots
            .iter()
            .filter(|sl| self.slot_on_air(sl, now) != OnAir::No)
            .collect();
        on.iter()
            .chain(e.slots.iter().collect::<Vec<_>>().iter())
            .find_map(|sl| self.site(e, sl, readme))
    }

    /// Kilometres from `loc` to [`Self::site_now`].
    pub fn distance_km(
        &self,
        e: &Entry,
        readme: &Readme,
        loc: (f64, f64),
        now: UtcNow,
    ) -> Option<f64> {
        let s = self.site_now(e, readme, now)?;
        Some(crate::dsc::geo::distance_km(loc.0, loc.1, s.lat, s.lon))
    }

    /// Whether the validity ended before `today` (year, month, day).
    pub fn expired(&self, today: (i32, u32, u32)) -> bool {
        self.header.valid_until.is_some_and(|end| today > end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "BC B26 - test
         Valid October 25, 2026 - March 28, 2027
765           0000-0900       CHN CNR5 Cross-Strait Radio  M   TWN         f
765           0900-1000       CHN CNR5 Cross-Strait Radio  M   TWN         f
765           1000-1705       CHN CNR5 Cross-Strait Radio  M   TWN         f
765           2055-2300       CHN CNR5 Cross-Strait Radio  M   TWN         f
765           2300-2400       CHN CNR5 Cross-Strait Radio  M   TWN         f
765           0120-0220       IRN IRIB Voice of I.R.Iran   UR  SAs         c
765           0220-1250       IRN IRIB Voice of I.R.Iran   A   ME          c
765           1250-1420       IRN IRIB Voice of I.R.Iran   UR  SAs         c
765           1620-0120       IRN IRIB Voice of I.R.Iran   A   ME          c
1566          1955-2010 Mo    SWZ Trans World Radio        DEN WAf         /BEN-p
1566          1955-2010 Sa    SWZ Trans World Radio        DIT WAf         /BEN-p
1566          2300-0100 Fr    SWZ Trans World Radio        E   WAf         /BEN-p
2598          0000-2400 USB   CAN VOK Labrador Coastguard  E   CAN         sa
6000          1000-1100 irr   CUB Radio Habana Cuba        S   Am          b
";

    fn at(hhmm: u16, weekday: u8) -> UtcNow {
        UtcNow { hhmm, weekday }
    }

    fn entry<'a>(s: &'a Schedule, name: &str) -> &'a Entry {
        s.entries.iter().find(|e| s.s(e.station) == name).unwrap()
    }

    #[test]
    fn lines_group_into_stations() {
        let s = Schedule::parse(SAMPLE);
        assert_eq!(s.lines, 14);
        assert_eq!(s.entries.len(), 5);
        let cnr = entry(&s, "CNR5 Cross-Strait Radio");
        assert_eq!(cnr.slots.len(), 5);
        assert_eq!(s.times(cnr), "2055-1705");
        assert_eq!(s.languages(cnr), "M");
        let irib = entry(&s, "IRIB Voice of I.R.Iran");
        assert_eq!(s.times(irib), "1620-1420");
        assert_eq!(s.languages(irib), "UR,A");
        assert_eq!(s.targets(irib), "SAs,ME");
        let twr = entry(&s, "Trans World Radio");
        assert_eq!(s.times(twr), "1955-2010 Mo, 1955-2010 Sa, 2300-0100 Fr");
    }

    #[test]
    fn on_air_by_time_and_day() {
        let s = Schedule::parse(SAMPLE);
        let cnr = entry(&s, "CNR5 Cross-Strait Radio");
        assert_eq!(s.on_air(cnr, at(1800, 3)), OnAir::No);
        assert_eq!(s.on_air(cnr, at(2100, 3)), OnAir::Yes);
        assert_eq!(s.on_air(cnr, at(30, 3)), OnAir::Yes);
        let twr = entry(&s, "Trans World Radio");
        assert_eq!(s.on_air(twr, at(2000, 1)), OnAir::Yes, "Monday");
        assert_eq!(s.on_air(twr, at(2000, 2)), OnAir::No, "Tuesday");
        // Friday's 2300-0100 is on air early on Saturday, not on Friday
        assert_eq!(s.on_air(twr, at(30, 6)), OnAir::Yes);
        assert_eq!(s.on_air(twr, at(30, 5)), OnAir::No);
        let cuba = entry(&s, "Radio Habana Cuba");
        assert_eq!(s.on_air(cuba, at(1030, 0)), OnAir::Maybe);
        assert_eq!(s.on_air(cuba, at(1130, 0)), OnAir::No);
    }

    #[test]
    fn lookup_and_find() {
        let s = Schedule::parse(SAMPLE);
        let near: Vec<&str> = s
            .near(766.0, 2.0)
            .map(|i| s.s(s.entries[i].station))
            .collect();
        assert_eq!(near, ["CNR5 Cross-Strait Radio", "IRIB Voice of I.R.Iran"]);
        assert!(s.near(770.0, 2.0).is_empty());
        assert_eq!(s.between(700.0, 2000.0).len(), 3);
        assert_eq!(s.find_name("HABANA").len(), 1);
        assert_eq!(s.find_name("iran").len(), 1, "in the name only");
        assert!(s.find_name("swz").is_empty(), "not the country");
        assert!(s.find_name("1566").is_empty(), "not the frequency");
        let mut r = Readme::default();
        r.languages.insert("UR".into(), "Urdu (230m)".into());
        let irib = entry(&s, "IRIB Voice of I.R.Iran");
        assert!(s.speaks(irib, "urdu", Some(&r)));
        assert!(s.speaks(irib, "ur", None));
        assert!(!s.speaks(irib, "dari", Some(&r)));
    }

    #[test]
    fn windows_in_local_time() {
        let s = Schedule::parse(SAMPLE);
        let twr = entry(&s, "Trans World Radio");
        assert_eq!(s.times_at(twr, 0), s.times(twr));
        // 2300-0100 Fr UTC is 0100-0300 Sa at UTC+2
        assert!(
            s.times_at(twr, 120).contains("0100-0300 Sa"),
            "{}",
            s.times_at(twr, 120)
        );
        let vok = entry(&s, "VOK Labrador Coastguard");
        assert_eq!(s.times_at(vok, 120), "0000-2400", "all day stays");
    }

    #[test]
    fn modes_from_the_lines() {
        let s = Schedule::parse(SAMPLE);
        assert_eq!(
            entry(&s, "VOK Labrador Coastguard").tuning,
            Tuning::Voice(Mode::Usb)
        );
        assert_eq!(
            entry(&s, "Radio Habana Cuba").tuning,
            Tuning::Voice(Mode::Am)
        );
        let cw = Schedule::parse(
            "18.1          0000-2400       RUS RDL Russian Navy         -CW RUS         xx",
        );
        assert_eq!(cw.entries[0].tuning, Tuning::Voice(Mode::Cw));
        // no mark: by the name and the band (the B26 files mark no utility)
        let u = Schedule::parse(
            "2860          0000-2400       IRL Shannon Aeradio I        E   NAO         s\n\
3855          0000-2400       D   DWD Pinneberg Met Fax        E   Eu          p",
        );
        assert_eq!(u.entries[0].tuning, Tuning::Voice(Mode::Usb));
        assert_eq!(u.entries[1].tuning, Tuning::Fax);
    }

    #[test]
    fn the_distance_to_the_site_on_air() {
        let s = Schedule::parse(SAMPLE);
        let r = Readme::parse("   IV) Transmitter site codes.\n   BEN: p-Parakou 09N20-02E38\n");
        let twr = entry(&s, "Trans World Radio");
        let km = s
            .distance_km(twr, &r, (54.687, 25.280), at(2000, 1))
            .unwrap();
        assert!((5300.0..5550.0).contains(&km), "{km}");
        assert!(
            s.distance_km(entry(&s, "Radio Habana Cuba"), &r, (0.0, 0.0), at(0, 0))
                .is_none()
        );
    }

    #[test]
    fn expiry() {
        let s = Schedule::parse(SAMPLE);
        assert!(!s.expired((2027, 3, 28)));
        assert!(s.expired((2027, 3, 29)));
    }
}
