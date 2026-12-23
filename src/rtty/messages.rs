//! RTTY's messages (0.4.31; day files 0.4.33): every character received
//! belongs to an entry. A message runs from `ZCZC` to `NNNN` (or to the
//! next `ZCZC` or a silence: incomplete); the text between two messages
//! (the idle `RYRY`, `CQ DE ...`, the frequency list, traffic sent without
//! the framing) is an entry of its own. As NAVTEX's, each closed entry is a
//! line of the day file `<dir>/<YYYY-MM-DD>.ndjson` (the local date of its
//! start):
//!
//! ```text
//! {"v":1,"mode":"rtty","utc":"2026-11-30T06:00:12Z","end":"2026-11-30T06:12:40Z",
//!  "khz":7646.0,"kind":"msg","id":"388","complete":true,"chars":412,
//!  "pair":"50/450","vfo":"Master","text":"FQEW77 EDZW 300600\n..."}
//! ```
//!
//! (one line in the file). `mode` tells the lines from NAVTEX's when both
//! share a folder. The framing is NAVTEX's (`navtex::frame::Framer`, one per
//! VFO).

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::dsc::record::TimeSource;
use crate::dsc::time::{self, TimeZone};
use crate::navtex::frame::{Frame, Framer, Kind, find_de};
use crate::navtex::held::Held;
use crate::rtty::stations::{self, Stations};

/// The project name in saved file names.
pub const PROJECT: &str = "shellsdr-rtty";

/// The schema version of a line.
pub const VERSION: u64 = 1;

/// The `mode` of an RTTY line.
pub const MODE: &str = "rtty";

/// The longest title or subject shown (characters).
const TITLE_MAX: usize = 60;

/// The file of what the VFOs have open, kept against a crash (0.6.38-b;
/// DSQrust's is `.dsqrust_rtty_open`, as both may write to one folder).
pub const HELD_FILE: &str = ".shellsdr_rtty_open";

/// Where an entry came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub vfo: String,
    pub khz: f64,
    /// The pair and the sense: `50/450`, `45.45/170 reverse`.
    pub pair: String,
    /// The recording played, and how its time was found.
    pub file: Option<(String, TimeSource)>,
}

/// A closed entry of the day in view.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub kind: Kind,
    /// Its first and last character (UTC s).
    pub start: i64,
    pub end: i64,
    /// A message's number after `ZCZC` (empty: none, or a text).
    pub id: String,
    /// `NNNN` closed it (a message).
    pub complete: bool,
    pub src: Source,
    /// The text: a message's body (between its `ZCZC` line and `NNNN`).
    pub text: String,
}

/// A row of the list: a closed entry or a VFO's entry being received.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub kind: Kind,
    pub start: i64,
    pub end: i64,
    pub id: String,
    /// A message's first line (the bulletin heading, `FQEW77 EDZW 300600`),
    /// a text's sender (`DE DDK2`).
    pub title: String,
    /// The line after it.
    pub subject: String,
    pub complete: bool,
    /// Still being received.
    pub open: bool,
    pub vfo: String,
    pub khz: f64,
}

/// The title and the subject of a text.
pub fn titles(kind: Kind, text: &str) -> (String, String) {
    let cut = |s: &str| s.chars().take(TITLE_MAX).collect::<String>();
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    if kind == Kind::Text
        && let Some((call, title)) = find_de(text)
    {
        return (format!("DE {call}"), cut(&title.unwrap_or_default()));
    }
    let a = lines.next().map(cut).unwrap_or_default();
    let b = lines.next().map(cut).unwrap_or_default();
    (a, b)
}

/// `Message 388`, `Message`, `Text`.
fn kind_label(kind: Kind, id: &str) -> String {
    match kind {
        Kind::Message if id.is_empty() => "Message".into(),
        Kind::Message => format!("Message {id}"),
        Kind::Text => "Text".into(),
    }
}

fn time_source_from(s: &str) -> TimeSource {
    match s {
        "filename" => TimeSource::Filename,
        "mtime" => TimeSource::Mtime,
        _ => TimeSource::Wallclock,
    }
}

/// The NDJSON line of an entry (no line feed), keys in a fixed order.
pub fn to_line(e: &Entry) -> String {
    let mut out = String::from("{");
    let mut put = |k: &str, v: Value| {
        if out.len() > 1 {
            out.push(',');
        }
        out.push_str(&Value::from(k).to_string());
        out.push(':');
        out.push_str(&v.to_string());
    };
    put("v", VERSION.into());
    put("mode", MODE.into());
    put("utc", time::iso_utc(e.start).into());
    put("end", time::iso_utc(e.end).into());
    put("khz", e.src.khz.into());
    put(
        "kind",
        match e.kind {
            Kind::Message => "msg",
            Kind::Text => "text",
        }
        .into(),
    );
    if e.kind == Kind::Message {
        put("id", e.id.clone().into());
        put("complete", e.complete.into());
    }
    put(
        "chars",
        (e.text.chars().filter(|c| !c.is_whitespace()).count() as u64).into(),
    );
    put("pair", e.src.pair.clone().into());
    put("vfo", e.src.vfo.clone().into());
    if let Some((f, ts)) = &e.src.file {
        put("file", f.clone().into());
        put("time_source", ts.name().into());
    }
    put("text", e.text.clone().into());
    out.push('}');
    out
}

/// A closed frame as an entry of `src`.
fn entry_of(f: Frame, src: Source) -> Entry {
    Entry {
        kind: f.kind,
        start: f.start as i64,
        end: f.end as i64,
        id: f.id.trim().to_string(),
        complete: f.complete,
        src,
        text: f.text,
    }
}

/// An entry from its line; None for a line that is not an RTTY one.
pub fn from_line(line: &str) -> Option<Entry> {
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("mode").and_then(Value::as_str) != Some(MODE) {
        return None;
    }
    let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let kind = match v.get("kind")?.as_str()? {
        "msg" => Kind::Message,
        "text" => Kind::Text,
        _ => return None,
    };
    let start = time::parse_iso_utc(&s("utc")?)?;
    Some(Entry {
        kind,
        start,
        end: s("end")
            .and_then(|e| time::parse_iso_utc(&e))
            .unwrap_or(start),
        id: s("id").unwrap_or_default(),
        complete: v.get("complete").and_then(Value::as_bool).unwrap_or(false),
        src: Source {
            vfo: s("vfo").unwrap_or_default(),
            khz: v.get("khz").and_then(Value::as_f64).unwrap_or(0.0),
            pair: s("pair").unwrap_or_default(),
            file: s("file").map(|f| (f, time_source_from(&s("time_source").unwrap_or_default()))),
        },
        text: s("text").unwrap_or_default(),
    })
}

/// An entry as saved and copied: its header, a blank line, the text.
pub fn detail_text(e: &Entry) -> String {
    let mut s = format!(
        "RTTY {}, {:.3} kHz, VFO {}\n{}, {} to {}",
        e.src.pair,
        e.src.khz,
        e.src.vfo,
        kind_label(e.kind, &e.id),
        time::iso_utc(e.start),
        time::iso_utc(e.end)
    );
    if e.kind == Kind::Message {
        s.push_str(if e.complete {
            ", complete"
        } else {
            ", incomplete"
        });
    }
    if let Some((f, _)) = &e.src.file {
        s.push_str(&format!("\nRecording {f}"));
    }
    s.push_str("\n\n");
    s.push_str(&e.text);
    s
}

/// The name an entry is saved under in `dir` (as NAVTEX's):
/// `shellsdr-rtty_20261130T060012Z_7646_388.txt`.
pub fn save_name(dir: &Path, e: &Entry) -> PathBuf {
    let stamp = time::iso_utc(e.start)
        .replace(['-', ':'], "")
        .trim_end_matches('Z')
        .to_string();
    let what = match e.kind {
        Kind::Message if !e.id.is_empty() => crate::vfo_app::file_safe(&e.id),
        Kind::Message => "msg".to_string(),
        Kind::Text => {
            find_de(&e.text).map_or("text".to_string(), |(c, _)| crate::vfo_app::file_safe(&c))
        }
    };
    dir.join(format!("{PROJECT}_{stamp}Z_{}_{what}.txt", e.src.khz))
}

fn append_line(path: &Path, line: &str) -> Result<(), String> {
    if let Some(d) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    f.write_all(format!("{line}\n").as_bytes())
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// The entries of every RTTY VFO: their framers, the day files, the day
/// in view and the selection.
#[derive(Debug)]
pub struct Log {
    dir: PathBuf,
    tz: TimeZone,
    /// The local date in view (`YYYY-MM-DD`) and whether it is today.
    day: String,
    today: bool,
    entries: Vec<Entry>,
    open: BTreeMap<String, (Framer, Source)>,
    selected: Option<usize>,
    follow: bool,
    /// The time of the latest text (UTC s; the file's during playback).
    clock: i64,
    error: Option<String>,
    /// How far the day file in view was read, and the lines this log wrote
    /// to it since (skipped when the file is followed).
    offset: u64,
    own_lines: HashMap<String, usize>,
    /// Messages and texts written (the Report counts them).
    pub written: (u64, u64),
    /// The station table (0.4.44): the built-in one with the user's
    /// `stations/rtty_stations.csv` over it.
    stations: Stations,
    /// The last station line made: its key (row, start, text length,
    /// location) and the line.
    station_cache: std::cell::RefCell<Option<(StationKey, String)>>,
    /// The Regulars view's counts (SPECIFICATION.md 61).
    regulars: crate::regulars::RegularsBook,
    /// What the VFOs have open, on disk (0.6.38-b).
    held: Held,
}

type StationKey = (usize, i64, usize, Option<(i64, i64)>);

impl Log {
    pub fn new(dir: PathBuf, tz: TimeZone, now: i64) -> Self {
        let day = time::local_date(now, time::offset_at(&tz, now));
        let mut l = Self {
            dir,
            tz,
            day,
            today: true,
            entries: Vec::new(),
            open: BTreeMap::new(),
            selected: None,
            follow: true,
            clock: now,
            error: None,
            offset: 0,
            own_lines: HashMap::new(),
            written: (0, 0),
            stations: Stations::builtin(),
            station_cache: Default::default(),
            regulars: {
                let mut b = crate::regulars::RegularsBook::new("rtty", super::regulars::sightings);
                b.utc_hours = true;
                b
            },
            held: Held::default(),
        };
        l.held = Held::new(&l.dir, HELD_FILE);
        l.load_stations();
        l.load();
        l.take_left();
        l
    }

    /// The station table of the folder; what could not be read in the
    /// user's file is told as an error.
    fn load_stations(&mut self) {
        let (st, notes) = Stations::load(&self.dir);
        self.stations = st;
        self.station_cache.replace(None);
        if let Some(n) = notes.into_iter().next() {
            self.error = Some(n);
        }
    }

    pub fn stations(&self) -> &Stations {
        &self.stations
    }

    /// Which station sent row `i` (spec 52), heard at `loc`: `DWD
    /// Pinneberg DDH7 (by its call), 1210 km, about German Bight`; empty
    /// when nothing is known.
    pub fn station_line(&self, i: usize, loc: Option<(f64, f64)>) -> String {
        let (Some(row), Some(text)) = (self.row(i), self.text(i)) else {
            return String::new();
        };
        let key: StationKey = (
            i,
            row.start,
            text.len(),
            loc.map(|(a, b)| ((a * 1e4) as i64, (b * 1e4) as i64)),
        );
        if let Some((k, line)) = self.station_cache.borrow().as_ref()
            && *k == key
        {
            return line.clone();
        }
        let before = i.min(self.entries.len());
        let earlier = stations::earlier_call(
            self.entries[..before]
                .iter()
                .map(|e| (e.src.khz, e.start, e.text.as_str())),
            row.khz,
            row.start,
        );
        let v = self.stations.identify(&stations::Query {
            khz: row.khz,
            utc: row.start as f64,
            text,
            loc,
            earlier: earlier.as_deref(),
        });
        let mut parts = Vec::new();
        if let Some(s) = v.station {
            let km = loc
                .map(|(a, b)| {
                    format!(
                        ", {:.0} km",
                        crate::dsc::geo::distance_km(a, b, s.lat, s.lon)
                    )
                })
                .unwrap_or_default();
            parts.push(format!("{} {} ({}){km}", s.name, s.call, v.how.label()));
        } else if v.about.is_some() {
            parts.push("sender unknown".to_string());
        }
        if let Some(a) = &v.about {
            parts.push(match &a.name {
                Some(n) => format!("about {}", crate::navtex::service::title_case(n)),
                None => format!("about {:.1} {:.1}", a.pos.0, a.pos.1),
            });
        }
        let line = parts.join(", ");
        self.station_cache.replace(Some((key, line.clone())));
        line
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn date(&self, t: i64) -> String {
        time::local_date(t, time::offset_at(&self.tz, t))
    }

    /// The Regulars view's counts (SPECIFICATION.md 61).
    pub fn regulars(&self) -> &crate::regulars::RegularsBook {
        &self.regulars
    }

    pub fn regulars_mut(&mut self) -> &mut crate::regulars::RegularsBook {
        &mut self.regulars
    }

    /// Keep the Regulars counted while their view is open (the period ends
    /// today, whichever day the list shows).
    pub fn tick_regulars(&mut self, now: i64, home: Option<(f64, f64)>) {
        self.regulars.poll();
        self.regulars.set_home(home);
        let today = self.date(now);
        self.regulars.keep_fresh(&self.dir, &today, now);
    }

    pub fn next_regulars_period(&mut self, now: i64) {
        let today = self.date(now);
        self.regulars.next_period(&self.dir, &today, now);
    }

    /// The time zone the days are local to.
    pub fn tz(&self) -> &TimeZone {
        &self.tz
    }

    /// Show the day of `utc` and select the entry that started then
    /// (the Regulars' Enter).
    pub fn show_entry_at(&mut self, utc: i64) {
        let Some(cur) = time::parse_iso_utc(&format!("{}T12:00:00Z", self.day)) else {
            return;
        };
        let Some(want) = time::parse_iso_utc(&format!("{}T12:00:00Z", self.date(utc))) else {
            return;
        };
        let days = (want - cur).div_euclid(86_400);
        if days != 0 {
            self.step_day(days);
        }
        if let Some(i) = self.entries.iter().position(|e| e.start == utc) {
            self.follow = false;
            self.select(i);
        }
    }

    /// Another folder: the day in view is read from it.
    pub fn set_dir(&mut self, dir: PathBuf) {
        if dir != self.dir {
            self.flush();
            self.held = Held::new(&dir, HELD_FILE);
        }
        self.dir = dir;
        self.regulars.reset();
        self.load_stations();
        self.load();
        self.take_left();
    }

    /// Save the live text (0.6.38-b): what every VFO has open becomes an
    /// entry, as `NNNN` would close it, and reception goes on. How many
    /// entries it made.
    pub fn save_live(&mut self) -> usize {
        let before = self.written;
        let names: Vec<String> = self.open.keys().cloned().collect();
        for n in names {
            if let Some((f, s)) = self.open.get_mut(&n) {
                let frames = f.cut();
                let s = s.clone();
                self.accept(frames, s);
            }
        }
        ((self.written.0 - before.0) + (self.written.1 - before.1)) as usize
    }

    /// What the VFOs have open, kept on disk every few seconds while it
    /// changes (a recording's not: it can be played again).
    fn keep_open(&mut self, now: i64) {
        let lines = self
            .open
            .values()
            .filter(|(_, s)| s.file.is_none())
            .filter_map(|(f, s)| f.peek().map(|fr| to_line(&entry_of(fr, s.clone()))))
            .collect();
        self.held.set(lines);
        if let Err(e) = self.held.tick(now) {
            self.error = Some(format!("cannot keep the live text: {e}"));
        }
    }

    /// What a program that ended without closing it left open: taken in as
    /// received then, unless the day in view has it already.
    fn take_left(&mut self) {
        let mut add = Vec::new();
        for line in self.held.take_left() {
            let Some(e) = from_line(&line) else {
                continue;
            };
            let have = self
                .entries
                .iter()
                .any(|o| o.start == e.start && o.kind == e.kind && o.src.vfo == e.src.vfo);
            if !have {
                add.push(e);
            }
        }
        for e in add {
            self.take_entry(e);
        }
    }

    /// The date in view and whether it is today.
    pub fn day(&self) -> (&str, bool) {
        (&self.day, self.today)
    }

    /// The day file in view.
    pub fn day_file(&self) -> PathBuf {
        self.dir.join(format!("{}.ndjson", self.day))
    }

    pub fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }

    fn load(&mut self) {
        self.entries.clear();
        self.own_lines.clear();
        self.offset = 0;
        if let Ok(c) = std::fs::read_to_string(self.day_file()) {
            // whole lines only: one being written is read when it ends
            let end = c.rfind('\n').map_or(0, |i| i + 1);
            self.offset = end as u64;
            self.entries.extend(c[..end].lines().filter_map(from_line));
        }
        // in the order received (a file grown by two programs may differ)
        self.entries.sort_by_key(|e| e.start);
        self.selected = None;
        if self.follow {
            self.last();
        }
    }

    /// Show the day `days` from the one in view (not after today's).
    pub fn step_day(&mut self, days: i64) {
        let Some(cur) = time::parse_iso_utc(&format!("{}T12:00:00Z", self.day)) else {
            return;
        };
        let want = time::local_date(cur + days * 86_400, 0);
        let today = self.date(self.clock);
        if want > today {
            return;
        }
        self.today = want == today;
        self.day = want;
        self.follow = self.today;
        self.load();
        if !self.today {
            self.first();
        }
    }

    /// Text that came from `src` at `t` (UTC s).
    pub fn push(&mut self, src: &Source, text: &str, t: f64) {
        self.clock_to(t as i64);
        let frames = match self.open.get_mut(&src.vfo) {
            Some((f, s)) if s == src => f.push(text, t),
            _ => {
                // a new VFO, or the same one retuned: what it had is closed
                self.close_vfo(&src.vfo);
                let mut f = Framer::default();
                let out = f.push(text, t);
                self.open.insert(src.vfo.clone(), (f, src.clone()));
                out
            }
        };
        self.accept(frames, src.clone());
    }

    /// The VFO's receiver is still on at `t`: close what was silent too long.
    pub fn tick(&mut self, vfo: &str, t: f64) {
        self.clock_to(t as i64);
        let Some((f, s)) = self.open.get_mut(vfo) else {
            return;
        };
        let frames = f.tick(t);
        let s = s.clone();
        self.accept(frames, s);
    }

    /// The VFO stopped receiving RTTY: close what it had open.
    pub fn close_vfo(&mut self, vfo: &str) {
        if let Some((mut f, s)) = self.open.remove(vfo) {
            let frames = f.flush();
            self.accept(frames, s);
        }
    }

    /// Close everything (the program ends).
    pub fn flush(&mut self) {
        let names: Vec<String> = self.open.keys().cloned().collect();
        for n in names {
            self.close_vfo(&n);
        }
        // everything open is in the day files now
        if let Err(e) = self.held.clear() {
            self.error = Some(e);
        }
    }

    /// The VFOs with a receiver here.
    pub fn vfos(&self) -> Vec<String> {
        self.open.keys().cloned().collect()
    }

    /// The time of the latest text (a file's, during playback: an old
    /// recording shows its own day).
    /// The periodic look at the disk (about once a second): today's list
    /// takes the lines another program (DSQrust, a second copy) appended
    /// to the day file, and turns to the new day at midnight when idle.
    pub fn follow_disk(&mut self, now: i64) {
        self.keep_open(now);
        if !self.today {
            return;
        }
        // not when the clock (a recording's time) chose the day
        if self.date(now) != self.day && self.date(self.clock) != self.day {
            self.clock = now;
            self.day = self.date(now);
            self.load();
            return;
        }
        if self.follow_file() && self.follow {
            self.last();
        }
    }

    /// Read the whole lines appended to the day file since the last read;
    /// whether any entry came.
    fn follow_file(&mut self) -> bool {
        let Ok(mut f) = std::fs::File::open(self.day_file()) else {
            return false;
        };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.offset {
            // the file was replaced or cut: read it again
            self.load();
            return true;
        }
        if len == self.offset || f.seek(SeekFrom::Start(self.offset)).is_err() {
            return false;
        }
        let mut bytes = Vec::new();
        if f.read_to_end(&mut bytes).is_err() {
            return false;
        }
        let Some(end) = bytes.iter().rposition(|&b| b == b'\n') else {
            return false;
        };
        self.offset += end as u64 + 1;
        let mut added = false;
        for line in bytes[..end].split(|&b| b == b'\n') {
            let Ok(line) = std::str::from_utf8(line) else {
                continue;
            };
            if line.trim().is_empty() {
                continue;
            }
            if let Some(n) = self.own_lines.get_mut(line) {
                *n -= 1;
                if *n == 0 {
                    self.own_lines.remove(line);
                }
                continue;
            }
            if let Some(e) = from_line(line) {
                let pos = self.entries.partition_point(|o| o.start <= e.start);
                self.entries.insert(pos, e);
                if let Some(s) = self.selected
                    && s >= pos
                {
                    self.selected = Some(s + 1);
                }
                added = true;
            }
        }
        added
    }

    fn clock_to(&mut self, t: i64) {
        self.clock = t;
        // past midnight on today's list: the new day
        if self.today && self.date(self.clock) != self.day {
            self.day = self.date(self.clock);
            self.load();
        }
    }

    fn accept(&mut self, frames: Vec<Frame>, src: Source) {
        for f in frames {
            self.take_entry(entry_of(f, src.clone()));
        }
        if self.follow {
            self.last();
        }
    }

    /// A closed entry to its day file and, in view, the list.
    fn take_entry(&mut self, e: Entry) {
        match self.write(&e) {
            Ok(()) => {
                match e.kind {
                    Kind::Message => self.written.0 += 1,
                    Kind::Text => self.written.1 += 1,
                }
                if self.date(e.start) == self.day {
                    *self.own_lines.entry(to_line(&e)).or_insert(0) += 1;
                    let sel = self.selected;
                    let pos = self.entries.partition_point(|o| o.start <= e.start);
                    self.entries.insert(pos, e);
                    if let Some(s) = sel
                        && s >= pos
                    {
                        self.selected = Some(s + 1);
                    }
                }
            }
            Err(err) => self.error = Some(err),
        }
    }

    fn write(&self, e: &Entry) -> Result<(), String> {
        let path = self.dir.join(format!("{}.ndjson", self.date(e.start)));
        append_line(&path, &to_line(e))
    }

    /// The open entries shown after the closed ones (today's list only).
    fn open_rows(&self) -> Vec<(&str, &Source, Kind, &str, &str, f64)> {
        if !self.today {
            return Vec::new();
        }
        self.open
            .iter()
            .filter_map(|(v, (f, s))| {
                let (k, id, text, start) = f.open_unit()?;
                Some((v.as_str(), s, k, id, text, start))
            })
            .collect()
    }

    pub fn len(&self) -> usize {
        self.entries.len() + self.open_rows().len()
    }

    /// The closed entries (the first rows).
    pub fn closed(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Row `i` of the list.
    pub fn row(&self, i: usize) -> Option<Row> {
        if let Some(e) = self.entries.get(i) {
            let (title, subject) = titles(e.kind, &e.text);
            return Some(Row {
                kind: e.kind,
                start: e.start,
                end: e.end,
                id: e.id.clone(),
                title,
                subject,
                complete: e.complete,
                open: false,
                vfo: e.src.vfo.clone(),
                khz: e.src.khz,
            });
        }
        let open = self.open_rows();
        let (vfo, s, kind, id, text, start) = open.get(i - self.entries.len())?;
        let (title, subject) = titles(*kind, text);
        Some(Row {
            kind: *kind,
            start: *start as i64,
            end: self.clock,
            id: id.trim().to_string(),
            title,
            subject,
            complete: false,
            open: true,
            vfo: vfo.to_string(),
            khz: s.khz,
        })
    }

    /// The text of row `i`.
    pub fn text(&self, i: usize) -> Option<&str> {
        if let Some(e) = self.entries.get(i) {
            return Some(&e.text);
        }
        let open = self.open_rows();
        open.get(i - self.entries.len()).map(|r| r.4)
    }

    /// The closed entry of row `i` (None: still being received).
    pub fn entry(&self, i: usize) -> Option<&Entry> {
        self.entries.get(i)
    }

    /// Where the selected entry is saved by default (as NAVTEX's: in the
    /// messages folder); None: none selected, or still being received.
    pub fn default_save_path(&self) -> Option<PathBuf> {
        Some(save_name(&self.dir, self.entry(self.selected()?)?))
    }

    /// Save the selected entry as text at `path`.
    pub fn save_selected(&self, path: &Path) -> Result<(), String> {
        let e = self
            .selected()
            .and_then(|i| self.entry(i))
            .ok_or("no closed entry selected")?;
        if let Some(d) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(d).map_err(|x| format!("{}: {x}", d.display()))?;
        }
        std::fs::write(path, detail_text(e)).map_err(|x| format!("{}: {x}", path.display()))
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected.filter(|&i| i < self.len())
    }

    pub fn select(&mut self, i: usize) {
        let n = self.len();
        if n == 0 {
            self.selected = None;
            return;
        }
        let i = i.min(n - 1);
        self.selected = Some(i);
        self.follow = self.today && i == n - 1;
    }

    pub fn move_by(&mut self, d: isize) {
        let n = self.len() as isize;
        if n == 0 {
            return;
        }
        let cur = self.selected().map_or(n - 1, |i| i as isize);
        self.select((cur + d).clamp(0, n - 1) as usize);
    }

    pub fn first(&mut self) {
        self.select(0);
    }

    pub fn last(&mut self) {
        let n = self.len();
        if n > 0 {
            self.select(n - 1);
        }
    }

    /// The newest row is selected as it comes.
    pub fn follow(&self) -> bool {
        self.follow
    }

    pub fn set_follow(&mut self, on: bool) {
        self.follow = on && self.today;
        if self.follow {
            self.last();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: f64 = 1_796_018_400.0; // 2026-11-30T06:00:00Z

    fn src() -> Source {
        Source {
            vfo: "Master".into(),
            khz: 7646.0,
            pair: "50/450".into(),
            file: None,
        }
    }

    fn feed(l: &mut Log, text: &str, t: f64) -> f64 {
        // a character every 0.15 s, as at 50 Bd
        let mut t = t;
        for ch in text.chars() {
            l.push(&src(), &ch.to_string(), t);
            t += 0.15;
        }
        t
    }

    fn tmp(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("shellsdr-rttymsg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    const IDLE: &str = "RYRYRYRYRYRYRYRYRYRYRYRYRYRYRYRY\nCQ CQ CQ DE DDK2 DDH7 DDK9\nFREQUENCIES   4583 KHZ   7646 KHZ   10100.8 KHZ\n";
    const MSG: &str = "ZCZC 388\nFQEW77 EDZW 300600\n\nWEATHER AND SEA BULLETIN WESTERN EUROPEAN SEA\nMO 30. 12Z: S-SW 7 9 5 M RAIN //\nNNNN\n";

    #[test]
    fn the_live_text_is_saved_on_request_and_what_a_crash_left_is_taken_in() {
        let dir = tmp("held");
        let mut l = Log::new(dir.clone(), TimeZone::UTC, T0 as i64);
        let t = feed(&mut l, IDLE, T0);
        assert!(l.row(0).unwrap().open);
        assert_eq!(l.save_live(), 1);
        assert_eq!(l.len(), 1);
        assert!(!l.row(0).unwrap().open, "closed by hand");
        // a message open, kept on disk, then the program dies
        feed(
            &mut l,
            "ZCZC 388\nFQEW77 EDZW 300600\n\nWEATHER AND SEA BULLETIN\n",
            t + 10.0,
        );
        l.follow_disk(T0 as i64 + 40);
        assert!(dir.join(HELD_FILE).exists());
        std::mem::forget(l);
        let mut next = Log::new(dir.clone(), TimeZone::UTC, T0 as i64 + 100);
        assert_eq!(next.len(), 2);
        let m = next.row(1).unwrap();
        assert_eq!(
            (m.kind, m.id.as_str(), m.complete),
            (Kind::Message, "388", false)
        );
        assert!(!dir.join(HELD_FILE).exists());
        next.flush();
        let again = Log::new(dir.clone(), TimeZone::UTC, T0 as i64 + 200);
        assert_eq!(again.len(), 2, "taken in once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_character_goes_to_an_entry_and_back_from_its_file() {
        let dir = tmp("all");
        let mut l = Log::new(dir.clone(), TimeZone::UTC, T0 as i64);
        let t = feed(&mut l, IDLE, T0);
        assert_eq!(l.len(), 1, "the idle text is being received");
        let r = l.row(0).unwrap();
        assert!(r.open && r.kind == Kind::Text);
        assert_eq!(r.title, "DE DDK2");
        let t = feed(&mut l, MSG, t);
        let t = feed(&mut l, IDLE, t);
        // the idle text closed at ZCZC, the message at NNNN, idle again open
        assert_eq!(l.len(), 3);
        let text = l.row(0).unwrap();
        assert!(!text.open && text.kind == Kind::Text);
        assert!(l.text(0).unwrap().contains("FREQUENCIES   4583 KHZ"));
        let m = l.row(1).unwrap();
        assert_eq!(m.kind, Kind::Message);
        assert_eq!(m.id, "388");
        assert!(m.complete);
        assert_eq!(m.title, "FQEW77 EDZW 300600");
        assert_eq!(m.subject, "WEATHER AND SEA BULLETIN WESTERN EUROPEAN SEA");
        assert!(l.text(1).unwrap().contains("12Z: S-SW"));
        assert!(!l.text(1).unwrap().contains("NNNN"));
        assert!(l.row(2).unwrap().open);
        assert_eq!(l.selected(), Some(2), "following the newest");
        // a new ZCZC cuts the open text; the message stays open, then
        // silence closes it incomplete
        let t = feed(&mut l, "ZCZC 389\nFQEW78 EDZW 300612\nGALE WARN", t);
        l.tick("Master", t + 10.0);
        assert!(l.row(3).unwrap().open);
        l.tick("Master", t + 31.0);
        let m2 = l.row(3).unwrap();
        assert!(!m2.open && !m2.complete && m2.id == "389");
        assert_eq!(l.written, (2, 2));
        // one day file in the folder itself, a line an entry
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["2026-11-30.ndjson".to_string()]);
        let day = std::fs::read_to_string(dir.join("2026-11-30.ndjson")).unwrap();
        assert_eq!(day.lines().count(), 4);
        assert!(day.starts_with("{\"v\":1,\"mode\":\"rtty\",\"utc\":\"2026-11-30T06:00:00Z\""));
        // NAVTEX does not take RTTY's lines when both share the folder
        assert!(
            day.lines()
                .all(|l| crate::navtex::record::Record::from_line(l).is_none())
        );
        let again = Log::new(dir.clone(), TimeZone::UTC, T0 as i64 + 600);
        assert_eq!(again.len(), 4);
        assert_eq!(again.row(1).unwrap(), Row { open: false, ..m });
        assert_eq!(again.text(1), l.text(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn today_takes_what_another_program_appends_to_the_day_file() {
        let dir = tmp("follow");
        let mut a = Log::new(dir.clone(), TimeZone::UTC, T0 as i64);
        let mut b = Log::new(dir.clone(), TimeZone::UTC, T0 as i64);
        let t = feed(&mut a, IDLE, T0);
        let t = feed(&mut a, MSG, t);
        feed(&mut a, IDLE, t);
        assert_eq!(b.len(), 0);
        // the other program's text and message come at the next look
        b.follow_disk(T0 as i64 + 60);
        assert_eq!(b.len(), 2);
        assert_eq!(b.row(1).unwrap().id, "388");
        assert_eq!(b.selected(), Some(1), "following the newest");
        // its own lines are not taken twice
        a.follow_disk(T0 as i64 + 60);
        assert_eq!(a.len(), 3, "two closed and the open text");
        // a line still being written waits for its end
        let path = dir.join("2026-11-30.ndjson");
        let line = std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .nth(1)
            .unwrap()
            .replace("388", "390");
        let (head, tail) = line.split_at(20);
        let append = |b: &[u8]| {
            std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap()
                .write_all(b)
                .unwrap()
        };
        append(head.as_bytes());
        b.follow_disk(T0 as i64 + 61);
        assert_eq!(b.len(), 2);
        append(format!("{tail}\n").as_bytes());
        b.follow_disk(T0 as i64 + 62);
        assert_eq!(b.len(), 3);
        assert_eq!(b.selected(), Some(2));
        // an earlier day in view is not followed
        b.step_day(-1);
        assert!(!b.day().1);
        b.follow_disk(T0 as i64 + 63);
        assert_eq!(b.len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_line_and_a_saved_entry() {
        let mut e = Entry {
            kind: Kind::Message,
            start: T0 as i64 + 12,
            end: T0 as i64 + 760,
            id: "388".into(),
            complete: true,
            src: src(),
            text: "FQEW77 EDZW 300600\n".into(),
        };
        let l = to_line(&e);
        assert_eq!(
            l,
            r#"{"v":1,"mode":"rtty","utc":"2026-11-30T06:00:12Z","end":"2026-11-30T06:12:40Z","khz":7646.0,"kind":"msg","id":"388","complete":true,"chars":16,"pair":"50/450","vfo":"Master","text":"FQEW77 EDZW 300600\n"}"#
        );
        assert_eq!(from_line(&l), Some(e.clone()));
        assert_eq!(
            detail_text(&e),
            "RTTY 50/450, 7646.000 kHz, VFO Master\nMessage 388, 2026-11-30T06:00:12Z to 2026-11-30T06:12:40Z, complete\n\nFQEW77 EDZW 300600\n"
        );
        assert_eq!(
            save_name(Path::new("/m"), &e),
            PathBuf::from("/m/shellsdr-rtty_20261130T060012Z_7646_388.txt")
        );
        // a played recording is named in the line
        e.src.file = Some((
            "20261130-060000Z_baseband_7646000Hz.wav".into(),
            TimeSource::Filename,
        ));
        let l = to_line(&e);
        assert!(l.contains(
            r#""file":"20261130-060000Z_baseband_7646000Hz.wav","time_source":"filename""#
        ));
        assert_eq!(from_line(&l), Some(e));
        // NAVTEX's lines, and other lines, are not RTTY's
        assert_eq!(
            from_line(r#"{"v":1,"utc":"2026-11-30T06:00:12Z","kind":"msg","text":""}"#),
            None
        );
        assert_eq!(from_line("some notes"), None);
    }

    #[test]
    fn earlier_days_are_browsed_and_today_follows() {
        let dir = tmp("days");
        let mut l = Log::new(dir.clone(), TimeZone::UTC, T0 as i64 - 86_400);
        feed(&mut l, MSG, T0 - 86_400.0);
        assert_eq!(l.len(), 1);
        // the next day comes: today's list is empty
        feed(&mut l, "RYRY", T0);
        assert_eq!(l.day().0, "2026-11-30");
        assert_eq!(l.len(), 1, "only the open text");
        l.step_day(-1);
        assert_eq!(l.day(), ("2026-11-29", false));
        assert_eq!(l.len(), 1);
        assert_eq!(l.row(0).unwrap().id, "388");
        assert!(!l.follow());
        l.step_day(1);
        l.step_day(1);
        assert_eq!(l.day(), ("2026-11-30", true), "not after today");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
