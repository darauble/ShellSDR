//! The RDS log (0.6.7-b, SPECIFICATION 65.1, 65.2): what each frequency's
//! stations said, as Markdown for Obsidian.
//!
//! - Each frequency (to 10 kHz) of a VFO keeps its own log; tuning back
//!   shows it again. A PI change is marked (`==🟡 …==`) and a station
//!   heading (`# PS`) follows, never cleared.
//! - Each field keeps a hash of every value seen: a new value gets a
//!   timestamped line, a known one only counts (first / last seen) in the
//!   `## Repeating` table at the end.
//! - A scrolling PS (pieces of a sentence a few seconds apart) is joined
//!   into one line.
//! - The logs share a memory limit: the frequency left longest ago goes
//!   first; then, in the current one, the oldest change lines (headings
//!   and the Repeating table kept), marked by a line.
//! - Every time is written twice: UTC, then local with its offset.
//! - PTY 31 (Alarm) is a `==🔴 …==` line and is handed out
//!   ([`RdsStore::take_alarms`]) for the notice, the Report and the alert
//!   day file.

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};

use super::decoder::{PTY_ALARM, RdsEvent, RdsInfo, pty_name};
use crate::dsc::time::{iso_local, iso_utc};

/// The frequency grid the logs are kept by (Hz): OIRT channels are 30 kHz
/// apart.
const GRID_HZ: u64 = 10_000;
/// PS changes closer than this are pieces of one scrolling text (s).
const SCROLL_GAP_S: f64 = 6.0;
/// The station's clock is told again when its difference from ours changes
/// by more than this (s).
const CLOCK_STEP_S: i64 = 90;
/// What an entry costs beside its text (bytes, roughly).
const ENTRY_COST: usize = 64;
const MB: usize = 1 << 20;

/// The log key of a frequency.
pub fn key_of(freq_hz: u64) -> u64 {
    (freq_hz + GRID_HZ / 2) / GRID_HZ * GRID_HZ
}

/// `102.6 MHz` (two decimals off the 100 kHz grid).
pub fn mhz(freq_hz: u64) -> String {
    if freq_hz.is_multiple_of(100_000) {
        format!("{:.1} MHz", freq_hz as f64 / 1e6)
    } else {
        format!("{:.2} MHz", freq_hz as f64 / 1e6)
    }
}

/// `2026-12-11T12:41:07Z / 2026-12-11 14:41:07+02:00`.
pub fn stamp(t: f64, offset_min: i32) -> String {
    let utc = t.floor() as i64;
    format!(
        "{} / {}",
        iso_utc(utc),
        iso_local(utc, offset_min * 60).replacen('T', " ", 1)
    )
}

/// A field whose values are counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    Ps,
    RadioText,
    Ptyn,
    Song,
    Ta,
    Tp,
    Clock,
}

impl Field {
    pub fn label(self) -> &'static str {
        match self {
            Field::Ps => "PS",
            Field::RadioText => "RadioText",
            Field::Ptyn => "PTYN",
            Field::Song => "Song",
            Field::Ta => "TA",
            Field::Tp => "TP",
            Field::Clock => "Clock",
        }
    }
}

/// A station section's heading values.
#[derive(Debug, Clone, Default, PartialEq)]
struct Station {
    pi: u16,
    /// PS names seen and how often (the most frequent heads the section).
    names: Vec<(String, u32)>,
    pty: u8,
    tp: bool,
    stereo: bool,
    first: (f64, i32),
    af: Vec<u32>,
    /// The PI before, and whether this PI is new on the frequency.
    change: Option<(u16, bool)>,
}

impl Station {
    fn name(&self) -> Option<&str> {
        let mut best: Option<&(String, u32)> = None;
        for n in &self.names {
            if best.is_none_or(|b| n.1 > b.1) {
                best = Some(n);
            }
        }
        best.map(|b| b.0.trim()).filter(|n| !n.is_empty())
    }

    fn vote(&mut self, ps: &str) {
        match self.names.iter_mut().find(|n| n.0 == ps) {
            Some(n) => n.1 += 1,
            None => self.names.push((ps.to_string(), 1)),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Entry {
    Station(Box<Station>),
    /// `key`: the counted value it shows (dropped with it when seen once).
    Line {
        t: f64,
        off: i32,
        text: String,
        key: Option<(Field, u64)>,
    },
    Song {
        t: f64,
        off: i32,
        text: String,
        key: Option<(Field, u64)>,
    },
    Alarm {
        t: f64,
        off: i32,
        text: String,
    },
}

impl Entry {
    fn cost(&self) -> usize {
        ENTRY_COST
            + match self {
                Entry::Station(s) => 64 + 8 * s.af.len() + s.names.len() * 24,
                Entry::Line { text, .. } | Entry::Song { text, .. } | Entry::Alarm { text, .. } => {
                    text.len()
                }
            }
    }
}

/// A value seen more than once.
#[derive(Debug, Clone, PartialEq)]
struct Repeat {
    text: String,
    count: u32,
    first: (f64, i32),
    last: (f64, i32),
}

/// An alarm (PTY 31) to tell.
#[derive(Debug, Clone, PartialEq)]
pub struct Alarm {
    pub t: f64,
    pub offset_min: i32,
    pub freq_hz: u64,
    pub pi: u16,
    pub ps: String,
    pub text: String,
}

impl Alarm {
    /// The Markdown line of the alert day file.
    pub fn line(&self) -> String {
        format!(
            "==🔴 {} ALARM (PTY 31): {} · PI {:04X} · {} · {}==",
            stamp(self.t, self.offset_min),
            if self.ps.is_empty() { "?" } else { &self.ps },
            self.pi,
            mhz(self.freq_hz),
            if self.text.is_empty() {
                "(no RadioText)"
            } else {
                &self.text
            }
        )
    }
}

/// One frequency's log.
#[derive(Debug, Clone)]
pub struct FreqLog {
    key: u64,
    entries: VecDeque<Entry>,
    repeats: HashMap<(Field, u64), Repeat>,
    /// The PIs heard here.
    pis: HashSet<u16>,
    cur_pi: Option<u16>,
    /// A PS run being collected: its pieces and the time of the last one.
    ps_run: Vec<(f64, i32, String)>,
    /// Whether the station's first PS is still to come.
    first_ps: bool,
    pty: u8,
    clock_diff: Option<i64>,
    bytes: usize,
    dropped: bool,
    /// When it was left (for the memory limit).
    left_at: f64,
}

fn hash_of(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// Join the pieces of a scrolling PS: a piece that begins with the end of
/// the text so far continues it, any other one is a new word.
pub fn join_pieces<'a>(pieces: impl IntoIterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for p in pieces {
        let p = p.trim();
        if p.is_empty() {
            continue;
        }
        let chars: Vec<char> = p.chars().collect();
        let tail: Vec<char> = out.chars().collect();
        let overlap = (2..=chars.len().min(tail.len()))
            .rev()
            .find(|k| tail[tail.len() - k..] == chars[..*k])
            .unwrap_or(0);
        if overlap == chars.len() {
            continue;
        }
        if overlap > 0 {
            out.extend(&chars[overlap..]);
        } else {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(p);
        }
    }
    out
}

impl FreqLog {
    fn new(key: u64) -> Self {
        Self {
            key,
            entries: VecDeque::new(),
            repeats: HashMap::new(),
            pis: HashSet::new(),
            cur_pi: None,
            ps_run: Vec::new(),
            first_ps: true,
            pty: 0,
            clock_diff: None,
            bytes: 0,
            dropped: false,
            left_at: 0.0,
        }
    }

    pub fn freq_hz(&self) -> u64 {
        self.key
    }

    /// The PIs heard on this frequency.
    pub fn heard(&self, pi: u16) -> bool {
        self.pis.contains(&pi)
    }

    fn push(&mut self, e: Entry) {
        self.bytes += e.cost();
        self.entries.push_back(e);
    }

    fn station_mut(&mut self) -> Option<&mut Station> {
        self.entries.iter_mut().rev().find_map(|e| match e {
            Entry::Station(s) => Some(s.as_mut()),
            _ => None,
        })
    }

    /// The current station's name (its most frequent PS).
    pub fn station_name(&self) -> Option<String> {
        self.entries.iter().rev().find_map(|e| match e {
            Entry::Station(s) => Some(s.name().map(str::to_string)),
            _ => None,
        })?
    }

    /// A value of `field`: true (a line) when new, else counted.
    fn value(&mut self, field: Field, text: &str, t: f64, off: i32) -> bool {
        let k = (field, hash_of(text));
        if let Some(r) = self.repeats.get_mut(&k) {
            r.count += 1;
            r.last = (t, off);
            return false;
        }
        self.bytes += ENTRY_COST + text.len();
        self.repeats.insert(
            k,
            Repeat {
                text: text.to_string(),
                count: 1,
                first: (t, off),
                last: (t, off),
            },
        );
        true
    }

    fn line(&mut self, field: Field, text: String, t: f64, off: i32) {
        if self.value(field, &text, t, off) {
            let key = Some((field, hash_of(&text)));
            self.push(Entry::Line { t, off, text, key });
        }
    }

    /// The PS run is over (a pause, a new station, tuned away).
    fn flush_ps(&mut self) {
        let run = std::mem::take(&mut self.ps_run);
        let Some((t, off, _)) = run.first().cloned() else {
            return;
        };
        let first = std::mem::replace(&mut self.first_ps, false);
        if run.len() == 1 {
            let ps = run[0].2.trim().to_string();
            if first {
                let k = (Field::Ps, hash_of(&ps));
                self.repeats.entry(k).or_insert(Repeat {
                    text: ps,
                    count: 1,
                    first: (t, off),
                    last: (t, off),
                });
            } else {
                if self.value(Field::Ps, &ps, t, off) {
                    self.push(Entry::Line {
                        t,
                        off,
                        text: format!("PS: {ps}"),
                        key: Some((Field::Ps, hash_of(&ps))),
                    });
                }
            }
            return;
        }
        let joined = join_pieces(run.iter().map(|r| r.2.as_str()));
        if self.value(Field::Ps, &joined, t, off) {
            self.push(Entry::Line {
                t,
                off,
                text: format!("PS: {joined}"),
                key: Some((Field::Ps, hash_of(&joined))),
            });
        }
    }

    fn ps(&mut self, ps: String, t: f64, off: i32) {
        if let Some(s) = self.station_mut() {
            s.vote(&ps);
        }
        let gap = self.ps_run.last().map(|r| t - r.0);
        if gap.is_some_and(|g| g > SCROLL_GAP_S) {
            self.flush_ps();
        }
        // a piece seen in this run again: the text came round, it is whole
        if self.ps_run.len() > 1 && self.ps_run.iter().any(|r| r.2 == ps) {
            self.flush_ps();
        }
        self.ps_run.push((t, off, ps));
    }

    fn apply(
        &mut self,
        t: f64,
        off: i32,
        e: &RdsEvent,
        info: &RdsInfo,
        stereo: bool,
    ) -> Option<Alarm> {
        if self.ps_run.last().is_some_and(|r| t - r.0 > SCROLL_GAP_S) {
            self.flush_ps();
        }
        match e {
            RdsEvent::Pi(pi) => {
                if self.cur_pi == Some(*pi) {
                    return None;
                }
                self.flush_ps();
                let change = self.cur_pi.map(|old| (old, !self.pis.contains(pi)));
                self.cur_pi = Some(*pi);
                self.pis.insert(*pi);
                self.first_ps = true;
                self.clock_diff = None;
                // a station heard here before keeps its name and AF list
                let known = self.entries.iter().rev().find_map(|e| match e {
                    Entry::Station(s) if s.pi == *pi => Some((s.names.clone(), s.af.clone())),
                    _ => None,
                });
                let (names, af) = known.unwrap_or_default();
                self.push(Entry::Station(Box::new(Station {
                    pi: *pi,
                    names,
                    pty: info.pty,
                    tp: info.tp,
                    stereo,
                    first: (t, off),
                    af,
                    change,
                })));
                self.pty = info.pty;
            }
            _ if self.cur_pi.is_none() => {}
            RdsEvent::Ps(ps) => self.ps(ps.clone(), t, off),
            RdsEvent::Rt(rt) => self.line(Field::RadioText, rt.clone(), t, off),
            RdsEvent::Ptyn(n) => self.line(Field::Ptyn, format!("PTYN: {n}"), t, off),
            RdsEvent::Ta(on) => self.line(
                Field::Ta,
                format!("Traffic announcement {}", if *on { "on" } else { "off" }),
                t,
                off,
            ),
            RdsEvent::Tp(on) => {
                let heading_only = self
                    .entries
                    .back()
                    .is_some_and(|e| matches!(e, Entry::Station(_)));
                if heading_only && let Some(s) = self.station_mut() {
                    s.tp = *on;
                } else {
                    self.line(
                        Field::Tp,
                        format!("Traffic programme {}", if *on { "on" } else { "off" }),
                        t,
                        off,
                    );
                }
            }
            RdsEvent::Pty(p) => {
                let old = std::mem::replace(&mut self.pty, *p);
                let heading_only = self
                    .entries
                    .back()
                    .is_some_and(|e| matches!(e, Entry::Station(_)));
                if heading_only && let Some(s) = self.station_mut() {
                    s.pty = *p;
                } else if old != *p {
                    self.push(Entry::Line {
                        t,
                        off,
                        text: format!("PTY: {} → {}", pty_name(old), pty_name(*p)),
                        key: None,
                    });
                }
                if *p == PTY_ALARM {
                    let text = info.rt.clone();
                    let ps = self.station_name().unwrap_or_default();
                    self.push(Entry::Alarm {
                        t,
                        off,
                        text: if text.is_empty() {
                            "(no RadioText)".into()
                        } else {
                            text.clone()
                        },
                    });
                    return Some(Alarm {
                        t,
                        offset_min: off,
                        freq_hz: self.key,
                        pi: self.cur_pi.unwrap_or(0),
                        ps,
                        text,
                    });
                }
            }
            RdsEvent::Song { artist, title } => {
                let text = format!("{artist} — {title}");
                if self.value(Field::Song, &text, t, off) {
                    let key = Some((Field::Song, hash_of(&text)));
                    let song = Entry::Song { t, off, text, key };
                    // the RadioText that named it came just before: the
                    // heading goes above it
                    let above = matches!(
                        self.entries.back(),
                        Some(Entry::Line { t: lt, text: lx, .. })
                            if (t - lt).abs() < 2.0 && lx.contains(title.as_str())
                    );
                    if above {
                        self.bytes += song.cost();
                        let at = self.entries.len() - 1;
                        self.entries.insert(at, song);
                    } else {
                        self.push(song);
                    }
                }
            }
            RdsEvent::Ct { utc, offset_min } => {
                let diff = utc - t.round() as i64;
                if self
                    .clock_diff
                    .is_none_or(|d| (d - diff).abs() > CLOCK_STEP_S)
                {
                    self.clock_diff = Some(diff);
                    let text = format!(
                        "Station clock: {} (UTC{}{:02}:{:02}), {}",
                        iso_utc(*utc),
                        if *offset_min < 0 { '-' } else { '+' },
                        offset_min.abs() / 60,
                        offset_min.abs() % 60,
                        clock_words(diff)
                    );
                    self.line(Field::Clock, text, t, off);
                }
            }
            RdsEvent::Af(af) => {
                let mut grew = 0;
                if let Some(s) = self.station_mut() {
                    grew = 8 * af.len().saturating_sub(s.af.len());
                    s.af = af.clone();
                }
                self.bytes += grew;
            }
            RdsEvent::Ecc(_) => {}
        }
        None
    }

    /// Drop the oldest change lines until it costs at most `limit`.
    fn trim(&mut self, limit: usize) {
        while self.bytes > limit {
            let Some(i) = self
                .entries
                .iter()
                .position(|e| !matches!(e, Entry::Station(_)))
            else {
                break;
            };
            if let Some(e) = self.entries.remove(i) {
                self.bytes = self.bytes.saturating_sub(e.cost());
                self.dropped = true;
                if let Entry::Line { key: Some(k), .. } | Entry::Song { key: Some(k), .. } = e
                    && self.repeats.get(&k).is_some_and(|r| r.count == 1)
                    && let Some(r) = self.repeats.remove(&k)
                {
                    self.bytes = self.bytes.saturating_sub(ENTRY_COST + r.text.len());
                }
            }
        }
    }

    /// The Markdown, `limit_mb` for the line telling of dropped lines;
    /// `heard_elsewhere(freq_hz, pi)` marks an AF with ✓.
    pub fn markdown(
        &self,
        limit_mb: usize,
        heard_elsewhere: &dyn Fn(u64, u16) -> bool,
    ) -> Vec<String> {
        let mut out = Vec::new();
        let mut first_station = true;
        for e in &self.entries {
            match e {
                Entry::Station(s) => {
                    if let Some((old, new)) = s.change {
                        if out.last().is_some_and(|l: &String| !l.is_empty()) {
                            out.push(String::new());
                        }
                        out.push(format!(
                            "==🟡 {} PI changed: {old:04X} → {:04X}{}==",
                            stamp(s.first.0, s.first.1),
                            s.pi,
                            if new { " (another station heard)" } else { "" }
                        ));
                    } else if !out.is_empty() {
                        out.push(String::new());
                    }
                    out.push(format!(
                        "# {}",
                        s.name()
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("PI {:04X}", s.pi))
                    ));
                    let mut head = format!("PI {:04X} · {}", s.pi, pty_name(s.pty));
                    if s.tp {
                        head.push_str(" · TP");
                    }
                    if s.stereo {
                        head.push_str(" · Stereo");
                    }
                    if first_station {
                        out.push(String::new());
                        out.push(format!("## {}", mhz(self.key)));
                        head.push_str(&format!(" · first heard {}", stamp(s.first.0, s.first.1)));
                    }
                    out.push(head);
                    if !s.af.is_empty() {
                        let list: Vec<String> =
                            s.af.iter()
                                .map(|khz| {
                                    let hz = u64::from(*khz) * 1000;
                                    let mark = if hz != self.key && heard_elsewhere(hz, s.pi) {
                                        " ✓"
                                    } else {
                                        ""
                                    };
                                    format!("{:.1}{mark}", f64::from(*khz) / 1000.0)
                                })
                                .collect();
                        out.push(format!("Alternative frequencies: {}", list.join(", ")));
                    }
                    if first_station && self.dropped {
                        out.push(String::new());
                        out.push(format!("… earlier changes dropped (limit {limit_mb} MB) …"));
                    }
                    out.push(String::new());
                    first_station = false;
                }
                Entry::Line { t, off, text, .. } => out.push(format!("{} {text}", stamp(*t, *off))),
                Entry::Song { t, off, text, .. } => {
                    if out.last().is_some_and(|l: &String| !l.is_empty()) {
                        out.push(String::new());
                    }
                    out.push(format!("## {} {text}", stamp(*t, *off)));
                }
                Entry::Alarm { t, off, text } => {
                    if out.last().is_some_and(|l: &String| !l.is_empty()) {
                        out.push(String::new());
                    }
                    out.push(format!("==🔴 {} ALARM (PTY 31): {text}==", stamp(*t, *off)));
                    out.push(String::new());
                }
            }
        }
        // a PS run still being collected
        if self.ps_run.len() > 1 {
            let (t, off, _) = &self.ps_run[0];
            out.push(format!(
                "{} PS: {} …",
                stamp(*t, *off),
                join_pieces(self.ps_run.iter().map(|r| r.2.as_str()))
            ));
        }
        let mut reps: Vec<(&(Field, u64), &Repeat)> =
            self.repeats.iter().filter(|(_, r)| r.count > 1).collect();
        if !reps.is_empty() {
            reps.sort_by(|a, b| {
                b.1.count
                    .cmp(&a.1.count)
                    .then(a.1.first.0.total_cmp(&b.1.first.0))
            });
            if out.last().is_some_and(|l| !l.is_empty()) {
                out.push(String::new());
            }
            out.push("## Repeating".into());
            out.push("| Field | Text | Count | First | Last |".into());
            out.push("|---|---|---|---|---|".into());
            for ((field, _), r) in reps {
                out.push(format!(
                    "| {} | {} | {} | {} | {} |",
                    field.label(),
                    r.text.replace('|', "\\|"),
                    r.count,
                    stamp(r.first.0, r.first.1),
                    stamp(r.last.0, r.last.1)
                ));
            }
        }
        while out.last().is_some_and(String::is_empty) {
            out.pop();
        }
        out
    }
}

/// `60 min ahead of ours`, `in step with ours`.
fn clock_words(diff_s: i64) -> String {
    let m = (diff_s as f64 / 60.0).round() as i64;
    match m {
        0 => "in step with ours".into(),
        m if m > 0 => format!("{m} min ahead of ours"),
        m => format!("{} min behind ours", -m),
    }
}

/// The logs of one VFO, with their memory limit.
#[derive(Debug, Clone)]
pub struct RdsStore {
    logs: Vec<FreqLog>,
    current: Option<u64>,
    limit_mb: usize,
    /// The local offset (minutes) at a UTC time.
    tz: fn(u64) -> i32,
    alarms: Vec<Alarm>,
    /// What the station says now, and whether the audio is stereo.
    pub now: Option<RdsInfo>,
}

impl Default for RdsStore {
    fn default() -> Self {
        Self::new(1)
    }
}

impl RdsStore {
    pub fn new(limit_mb: usize) -> Self {
        Self {
            logs: Vec::new(),
            current: None,
            limit_mb: limit_mb.clamp(1, 5),
            tz: crate::schedule::window::local_offset_min,
            alarms: Vec::new(),
            now: None,
        }
    }

    /// A log without a limit (a recording's `.md`).
    pub fn unlimited() -> Self {
        Self {
            limit_mb: usize::MAX / MB,
            ..Self::new(1)
        }
    }

    /// The same with a fixed time zone (tests, files).
    pub fn with_tz(mut self, tz: fn(u64) -> i32) -> Self {
        self.tz = tz;
        self
    }

    /// The memory limit (MB, 1..5).
    pub fn set_limit_mb(&mut self, mb: usize) {
        self.limit_mb = mb.clamp(1, 5);
        self.enforce();
    }

    pub fn limit_mb(&self) -> usize {
        self.limit_mb
    }

    /// Bytes held (roughly).
    pub fn bytes(&self) -> usize {
        self.logs.iter().map(|l| l.bytes).sum()
    }

    /// Tuned to `freq_hz` (at `t`): its log becomes the current one.
    pub fn tune(&mut self, freq_hz: u64, t: f64) {
        let key = key_of(freq_hz);
        if self.current == Some(key) {
            return;
        }
        if let Some(old) = self
            .current
            .and_then(|k| self.logs.iter_mut().find(|l| l.key == k))
        {
            old.flush_ps();
            old.left_at = t;
        }
        self.current = Some(key);
        self.now = None;
    }

    /// A report of the receiver on `freq_hz`.
    pub fn apply(&mut self, freq_hz: u64, report: &super::RdsReport) {
        let t_now = report
            .events
            .last()
            .map(|e| e.0)
            .unwrap_or_else(super::now_utc);
        self.tune(freq_hz, t_now);
        let key = key_of(freq_hz);
        if !report.events.is_empty() && !self.logs.iter().any(|l| l.key == key) {
            self.logs.push(FreqLog::new(key));
        }
        let tz = self.tz;
        if let Some(log) = self.logs.iter_mut().find(|l| l.key == key) {
            for (t, e) in &report.events {
                let off = tz(*t as u64);
                if let Some(a) = log.apply(*t, off, e, &report.info, report.stereo) {
                    self.alarms.push(a);
                }
            }
            if let Some(s) = log.station_mut()
                && report.stereo
            {
                s.stereo = true;
            }
        }
        self.now = Some(report.info.clone());
        self.enforce();
    }

    /// A late report of `freq_hz`, where the VFO no longer is: its events
    /// go to that frequency's log; what is current stays.
    pub fn apply_elsewhere(&mut self, freq_hz: u64, report: &super::RdsReport) {
        if report.events.is_empty() {
            return;
        }
        let key = key_of(freq_hz);
        if !self.logs.iter().any(|l| l.key == key) {
            let mut l = FreqLog::new(key);
            l.left_at = report.events[0].0;
            self.logs.push(l);
        }
        let tz = self.tz;
        if let Some(log) = self.logs.iter_mut().find(|l| l.key == key) {
            for (t, e) in &report.events {
                if let Some(a) = log.apply(*t, tz(*t as u64), e, &report.info, report.stereo) {
                    self.alarms.push(a);
                }
            }
        }
        self.enforce();
    }

    /// Keep within the limit: frequencies left longest ago go first, then
    /// the current one's oldest lines.
    fn enforce(&mut self) {
        let limit = self.limit_mb * MB;
        while self.bytes() > limit && self.logs.len() > 1 {
            let cur = self.current;
            let Some(i) = self
                .logs
                .iter()
                .enumerate()
                .filter(|(_, l)| Some(l.key) != cur)
                .min_by(|a, b| a.1.left_at.total_cmp(&b.1.left_at))
                .map(|(i, _)| i)
            else {
                break;
            };
            self.logs.remove(i);
        }
        if self.bytes() > limit
            && let Some(l) = self.logs.first_mut()
        {
            l.trim(limit);
        }
    }

    /// The alarms since the last call.
    pub fn take_alarms(&mut self) -> Vec<Alarm> {
        std::mem::take(&mut self.alarms)
    }

    /// The log of `freq_hz`, if any.
    pub fn log(&self, freq_hz: u64) -> Option<&FreqLog> {
        let key = key_of(freq_hz);
        self.logs.iter().find(|l| l.key == key)
    }

    /// The current frequency's log.
    pub fn current(&self) -> Option<&FreqLog> {
        self.current
            .and_then(|k| self.logs.iter().find(|l| l.key == k))
    }

    /// Every log (for search and the spectrum's names).
    pub fn logs(&self) -> &[FreqLog] {
        &self.logs
    }

    /// The Markdown of every frequency's log, in the order they began, a
    /// blank line between (a recording's `.md`: what was heard while it
    /// ran, wherever the VFO is at its end; 0.6.15-b).
    pub fn markdown_all(&self) -> Vec<String> {
        let heard = |hz: u64, pi: u16| self.log(hz).is_some_and(|l| l.heard(pi));
        let mut out = Vec::new();
        for l in &self.logs {
            let md = l.markdown(self.limit_mb, &heard);
            if md.is_empty() {
                continue;
            }
            if !out.is_empty() {
                out.push(String::new());
            }
            out.extend(md);
        }
        out
    }

    /// The Markdown of `freq_hz`'s log (empty without one).
    pub fn markdown(&self, freq_hz: u64) -> Vec<String> {
        let heard = |hz: u64, pi: u16| self.log(hz).is_some_and(|l| l.heard(pi));
        self.log(freq_hz)
            .map(|l| l.markdown(self.limit_mb, &heard))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rds::RdsReport;

    fn tz(_: u64) -> i32 {
        120
    }

    const T0: f64 = 1_796_992_800.0; // 2026-12-11T12:40:00Z

    fn report(events: Vec<(f64, RdsEvent)>) -> RdsReport {
        RdsReport {
            info: RdsInfo::default(),
            events,
            stereo: true,
            freq_hz: 0,
        }
    }

    fn feed(s: &mut RdsStore, hz: u64, ev: Vec<(f64, RdsEvent)>) {
        s.apply(hz, &report(ev));
    }

    #[test]
    fn times_are_written_twice() {
        assert_eq!(
            stamp(T0 + 67.4, 120),
            "2026-12-11T12:41:07Z / 2026-12-11 14:41:07+02:00"
        );
        assert_eq!(mhz(102_600_000), "102.6 MHz");
        assert_eq!(mhz(106_650_000), "106.65 MHz");
        assert_eq!(key_of(107_104_000), 107_100_000);
    }

    #[test]
    fn scrolling_ps_pieces_join_into_words() {
        assert_eq!(
            join_pieces(["ONEREPUB", "KALEDOMA", "EDOMATAS"]),
            "ONEREPUB KALEDOMATAS"
        );
        assert_eq!(join_pieces(["  M1", "M1", "SU"]), "M1 SU");
    }

    #[test]
    fn a_station_its_changes_a_song_a_pi_change_and_the_repeats() {
        let mut s = RdsStore::new(1).with_tz(tz);
        let f = 102_600_000;
        use RdsEvent::*;
        feed(
            &mut s,
            f,
            vec![
                (T0 + 2.0, Pi(0x5201)),
                (T0 + 2.0, Pty(1)),
                (T0 + 2.0, Tp(true)),
                (T0 + 3.0, Ps("LRT RAD ".into())),
                (T0 + 15.0, Rt("LRT Radijas – žinios".into())),
                (T0 + 100.0, Pty(10)),
                (
                    T0 + 200.0,
                    Song {
                        artist: "Foje".into(),
                        title: "Laikas".into(),
                    },
                ),
                (T0 + 210.0, Rt("www.lrt.lt".into())),
                (T0 + 220.0, Rt("LRT Radijas – žinios".into())),
                (T0 + 230.0, Rt("www.lrt.lt".into())),
                (T0 + 400.0, Af(vec![99_100, 100_600])),
                (T0 + 500.0, Pi(0x6203)),
                (T0 + 501.0, Ps("XYZ".into())),
                (T0 + 600.0, Pi(0x5201)),
            ],
        );
        // 99.1 heard with the same PI
        feed(&mut s, 99_100_000, vec![(T0 + 700.0, Pi(0x5201))]);
        let md = s.markdown(f).join("\n");
        let want = "\
# LRT RAD

## 102.6 MHz
PI 5201 · News · TP · Stereo · first heard 2026-12-11T12:40:02Z / 2026-12-11 14:40:02+02:00
Alternative frequencies: 99.1 ✓, 100.6

2026-12-11T12:40:15Z / 2026-12-11 14:40:15+02:00 LRT Radijas – žinios
2026-12-11T12:41:40Z / 2026-12-11 14:41:40+02:00 PTY: News → Pop Music

## 2026-12-11T12:43:20Z / 2026-12-11 14:43:20+02:00 Foje — Laikas
2026-12-11T12:43:30Z / 2026-12-11 14:43:30+02:00 www.lrt.lt

==🟡 2026-12-11T12:48:20Z / 2026-12-11 14:48:20+02:00 PI changed: 5201 → 6203 (another station heard)==
# XYZ
PI 6203 · None · Stereo

==🟡 2026-12-11T12:50:00Z / 2026-12-11 14:50:00+02:00 PI changed: 6203 → 5201==
# LRT RAD
PI 5201 · None · Stereo
Alternative frequencies: 99.1 ✓, 100.6

## Repeating
| Field | Text | Count | First | Last |
|---|---|---|---|---|
| RadioText | LRT Radijas – žinios | 2 | 2026-12-11T12:40:15Z / 2026-12-11 14:40:15+02:00 | 2026-12-11T12:43:40Z / 2026-12-11 14:43:40+02:00 |
| RadioText | www.lrt.lt | 2 | 2026-12-11T12:43:30Z / 2026-12-11 14:43:30+02:00 | 2026-12-11T12:43:50Z / 2026-12-11 14:43:50+02:00 |";
        assert_eq!(md, want, "\n{md}");
    }

    #[test]
    fn a_scrolling_ps_is_one_line_and_its_next_round_only_counts() {
        let mut s = RdsStore::new(1).with_tz(tz);
        let f = 106_600_000;
        use RdsEvent::*;
        let mut ev = vec![(T0, Pi(0xCA01)), (T0 + 1.0, Ps("   M1".into()))];
        for round in 0..3 {
            let t = T0 + 30.0 + 20.0 * f64::from(round);
            ev.push((t, Ps("ONEREPUB".into())));
            ev.push((t + 2.0, Ps("KALEDOMA".into())));
            ev.push((t + 4.0, Ps("EDOMATAS".into())));
            ev.push((t + 6.0, Ps("   M1".into())));
        }
        ev.push((T0 + 200.0, Rt("x".into())));
        feed(&mut s, f, ev);
        let md = s.markdown(f);
        let ps: Vec<&String> = md.iter().filter(|l| l.contains("PS:")).collect();
        assert_eq!(ps.len(), 1, "{md:#?}");
        assert!(ps[0].ends_with("PS: ONEREPUB KALEDOMATAS M1"), "{md:#?}");
        assert!(md[0] == "# M1", "the most frequent name heads it: {md:#?}");
        assert!(
            md.iter()
                .any(|l| l.starts_with("| PS | ONEREPUB KALEDOMATAS M1 | 3 |")),
            "{md:#?}"
        );
    }

    #[test]
    fn a_song_heads_the_radiotext_that_named_it() {
        let mut s = RdsStore::new(1).with_tz(tz);
        use RdsEvent::*;
        feed(
            &mut s,
            107_100_000,
            vec![
                (T0, Pi(0xCA45)),
                (T0 + 5.0, Rt("NAUGHTY BOY - La La La".into())),
                (
                    T0 + 5.0,
                    Song {
                        artist: "NAUGHTY BOY".into(),
                        title: "La La La".into(),
                    },
                ),
            ],
        );
        let md = s.markdown(107_100_000);
        let n = md.len();
        assert!(
            md[n - 2].starts_with("## ") && md[n - 2].ends_with("NAUGHTY BOY — La La La"),
            "{md:#?}"
        );
        assert!(md[n - 1].ends_with(" NAUGHTY BOY - La La La"), "{md:#?}");
    }

    #[test]
    fn an_alarm_is_red_and_handed_out() {
        let mut s = RdsStore::new(1).with_tz(tz);
        let mut r = report(vec![
            (T0, RdsEvent::Pi(0x5201)),
            (T0 + 1.0, RdsEvent::Ps("LRT".into())),
            (T0 + 9.0, RdsEvent::Pty(31)),
        ]);
        r.info.rt = "Civil defence warning".into();
        s.apply(102_600_000, &r);
        let a = s.take_alarms();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].ps, "LRT");
        assert_eq!(
            a[0].line(),
            "==🔴 2026-12-11T12:40:09Z / 2026-12-11 14:40:09+02:00 ALARM (PTY 31): LRT · PI 5201 · 102.6 MHz · Civil defence warning=="
        );
        let md = s.markdown(102_600_000);
        assert!(
            md.iter().any(|l| l.starts_with("==🔴 ")
                && l.ends_with("ALARM (PTY 31): Civil defence warning==")),
            "{md:#?}"
        );
        assert!(s.take_alarms().is_empty());
    }

    #[test]
    fn the_log_sticks_to_the_frequency_and_the_limit_drops_the_oldest() {
        let mut s = RdsStore::new(1).with_tz(tz);
        use RdsEvent::*;
        feed(
            &mut s,
            102_600_000,
            vec![(T0, Pi(0x5201)), (T0 + 1.0, Rt("a".into()))],
        );
        feed(&mut s, 99_100_000, vec![(T0 + 10.0, Pi(0x6203))]);
        // back: the earlier text is there, no PI change
        feed(&mut s, 102_610_000, vec![(T0 + 20.0, Pi(0x5201))]);
        let md = s.markdown(102_600_000);
        assert!(md.iter().any(|l| l.ends_with(" a")));
        assert!(!md.iter().any(|l| l.contains("PI changed")), "{md:#?}");
        // fill past 1 MB with distinct texts on one more frequency
        let long = "x".repeat(900);
        let ev: Vec<_> = (0..1500)
            .map(|i| (T0 + 30.0 + f64::from(i), Rt(format!("{i} {long}"))))
            .chain([(T0 + 29.0, Pi(0x7000))])
            .collect();
        let mut ev = ev;
        ev.sort_by(|a, b| a.0.total_cmp(&b.0));
        feed(&mut s, 95_000_000, ev);
        assert!(s.bytes() <= MB, "{}", s.bytes());
        assert!(s.log(99_100_000).is_none(), "left longest ago: gone");
        let md = s.markdown(95_000_000);
        assert!(
            md.iter()
                .any(|l| l == "… earlier changes dropped (limit 1 MB) …")
        );
        assert!(md[0] == "# PI 7000", "the heading stays");
        assert!(md.last().unwrap().contains("1499 x"), "the newest stay");
    }
}
