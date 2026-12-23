//! The WSJT service (spec 71.6): every WSJT VFO's decodes to the day files
//! `<dir>/YYYY-MM-DD.ndjson` (local date, as the other decoders), the
//! latest of them for the view, the stations heard, the watch list (a bell
//! when a watched call is heard or called), each channel's counts, each
//! VFO's status, and the clock check (71.5: the median DT of the last
//! decodes). The view's state (tab, selection, filters) lives here too.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::Status;
use super::dials::Sub;
use super::record::Record;
use super::tele::{self, Ext, ExtField, Field, Fix, Scheme, Telemetry};
use super::worker::Done;
use crate::dsc::record::TimeSource;
use crate::dsc::time::{self, TimeZone};
use crate::vfo::types::Settings;

/// Decodes kept for the view.
pub const RECENT: usize = 1000;
/// Decodes the clock check takes its median of, and the least it needs.
const DT_WINDOW: usize = 50;
const DT_MIN: usize = 5;
/// Past this median DT (s) the clock is reported off (FT8 stops near 2.5 s).
pub const DT_WARN_S: f64 = 1.0;

/// The settings keys of the view's preferences (not the processor's).
pub const WATCH: &str = "watch";
pub const SOUND: &str = "sound";
pub const BALLOONS: &str = "balloons";
/// Regular WSPR messages kept for pairing with telemetry (s).
const REGULAR_KEEP_S: i64 = 12 * 60;

/// A balloon followed by its call (spec 71.7).
#[derive(Debug, Clone, PartialEq)]
pub struct Tracked {
    pub call: String,
    pub scheme: Scheme,
    /// U4B: its channel.
    pub channel: Option<u16>,
}

impl Tracked {
    pub fn text(&self) -> String {
        match self.channel {
            Some(c) => format!("{} {} {c}", self.call, self.scheme.name()),
            None => format!("{} {}", self.call, self.scheme.name()),
        }
    }
}

/// `LY2BOS U4B 123, SP9ABC Zachtek`: unreadable entries are the error.
pub fn parse_balloons(s: &str) -> Result<Vec<Tracked>, String> {
    let mut out = Vec::new();
    for e in s.split([',', ';']).map(str::trim).filter(|e| !e.is_empty()) {
        let w: Vec<&str> = e.split_whitespace().collect();
        let bad = || format!("`{e}`: write CALL U4B CHANNEL or CALL Zachtek");
        let (call, scheme) = match w.as_slice() {
            [c, sc, ..] => (c.to_ascii_uppercase(), Scheme::parse(sc).ok_or_else(bad)?),
            _ => return Err(bad()),
        };
        let channel = match (scheme, w.get(2)) {
            (Scheme::U4b, Some(c)) => Some(
                c.parse::<u16>()
                    .ok()
                    .filter(|c| *c < 600)
                    .ok_or_else(|| format!("`{e}`: the channel is 0 to 599"))?,
            ),
            (Scheme::U4b, None) => return Err(format!("`{e}`: U4B needs its channel (0 to 599)")),
            (Scheme::Zachtek, _) => None,
        };
        if call.starts_with('?') || call.len() < 3 || call == "CALL" {
            return Err(format!("`{e}`: the flight's call first"));
        }
        out.push(Tracked {
            call,
            scheme,
            channel,
        });
    }
    Ok(out)
}

/// A balloon heard (Balloons tab): its last fix and how many today.
#[derive(Debug, Clone, PartialEq)]
pub struct Balloon {
    pub key: String,
    pub fix: Fix,
    pub utc: i64,
    pub fixes: u64,
    pub snr_db: f64,
    pub dial_hz: f64,
    pub km: Option<f64>,
}

/// A watched call's `WATCH` line again only after this long (s).
pub const WATCH_MEMORY_S: i64 = 600;

/// What was accepted since the Report last asked (spec 71.6).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reported {
    /// Decodes by mode.
    pub ft8: u64,
    pub ft4: u64,
    pub wspr: u64,
    /// The later modes' (71.20), each.
    pub later: BTreeMap<Sub, u64>,
    /// Telemetry decodes made into a balloon's fix.
    pub fixes: u64,
    /// Slots the decode worker dropped.
    pub dropped: u64,
    /// The calls heard, and the balloons (their key: the call, `?347`).
    pub stations: BTreeSet<String>,
    pub balloons: BTreeSet<String>,
    /// Lines for the log, with the dial (Hz): a watched call heard
    /// (`WATCH ...`, once in [`WATCH_MEMORY_S`] per call) and each
    /// followed balloon's fix (`BALLOON ...`).
    pub events: Vec<(String, u64)>,
}

/// Where a slot came from (the app knows; the processor does not).
#[derive(Debug, Clone, PartialEq)]
pub struct Origin {
    pub vfo: String,
    pub time_source: TimeSource,
    /// The recording played, by name.
    pub file: Option<String>,
}

/// The view's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Decodes,
    Stations,
    Balloons,
    Channels,
    Regulars,
}

impl Tab {
    pub const ALL: [Tab; 5] = [
        Tab::Decodes,
        Tab::Stations,
        Tab::Balloons,
        Tab::Channels,
        Tab::Regulars,
    ];

    pub fn next(self) -> Tab {
        match self {
            Tab::Decodes => Tab::Stations,
            Tab::Stations => Tab::Balloons,
            Tab::Balloons => Tab::Channels,
            Tab::Channels => Tab::Regulars,
            Tab::Regulars => Tab::Decodes,
        }
    }
}

/// The view's preferences, kept in the VFO's settings.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Prefs {
    /// Calls watched (upper case).
    pub watch: Vec<String>,
    /// The bell when a watched call is heard.
    pub sound: bool,
    /// The balloons followed.
    pub balloons: Vec<Tracked>,
}

impl Prefs {
    pub fn from_settings(s: &Settings) -> Prefs {
        Prefs {
            watch: parse_calls(s.get(WATCH).and_then(Value::as_str).unwrap_or("")),
            sound: s.get(SOUND).and_then(Value::as_bool).unwrap_or(true),
            balloons: parse_balloons(s.get(BALLOONS).and_then(Value::as_str).unwrap_or(""))
                .unwrap_or_default(),
        }
    }

    pub fn write_to(&self, s: &mut Settings) {
        s.insert(WATCH.into(), Value::from(self.watch.join(",")));
        s.insert(SOUND.into(), Value::from(self.sound));
        let b: Vec<String> = self.balloons.iter().map(Tracked::text).collect();
        s.insert(BALLOONS.into(), Value::from(b.join(", ")));
    }
}

/// `dl1abc, LY2BOS;;` → `DL1ABC`, `LY2BOS` (repeats dropped).
pub fn parse_calls(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in s
        .split([',', ';', ' '])
        .map(|c| c.trim().to_ascii_uppercase())
    {
        if !c.is_empty() && !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

/// A call heard (Stations tab).
#[derive(Debug, Clone, PartialEq)]
pub struct Station {
    pub call: String,
    pub first: i64,
    pub last: i64,
    pub count: u64,
    pub best_snr: f64,
    /// The last locator it gave, and the distance to it.
    pub grid: String,
    pub km: Option<f64>,
    pub subs: BTreeSet<Sub>,
    /// Dials heard on (kHz, rounded).
    pub dials: BTreeSet<u64>,
    /// It called CQ.
    pub cq: bool,
}

/// A GPS message's cell: (the window's start, dial Hz, channel, row,
/// column, altitude m, speed kn).
type GpsCell = (i64, u64, Option<u16>, f64, f64, u32, u32);

/// A channel's counts (Channels tab).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ChannelCounts {
    pub slots: u64,
    pub decodes: u64,
    /// The last slot's decodes and start.
    pub last: u64,
    pub last_utc: i64,
    /// Its decoding time (ms).
    pub last_ms: f64,
}

#[derive(Debug)]
pub struct WsjtService {
    dir: PathBuf,
    tz: TimeZone,
    location: Option<(f64, f64)>,
    prefs: Prefs,
    recent: VecDeque<Record>,
    stations: BTreeMap<String, Station>,
    balloons: BTreeMap<String, Balloon>,
    /// The regular WSPR messages of the last minutes: (slot, dial Hz,
    /// lane, call, grid4).
    wspr_regulars: VecDeque<(i64, u64, Option<u8>, String, String)>,
    /// The GPS cells of the last minutes, for the Tracker's sub-cell:
    /// (the window's start, dial Hz, channel, row, column, altitude m,
    /// speed kn).
    gps_cells: VecDeque<GpsCell>,
    /// The flights' own field lists: (call, kind 0 or 15).
    ext_fields: BTreeMap<(String, u8), Vec<Field>>,
    channels: BTreeMap<(u64, Sub), ChannelCounts>,
    status: BTreeMap<String, Status>,
    /// Decodes and slots since start, by mode.
    counts: BTreeMap<Sub, (u64, u64)>,
    /// The latest FT8 / FT4 DTs (WSPR's DT is coarse) of live slots.
    dts: VecDeque<f64>,
    notice: Option<String>,
    bell: bool,
    reported: Reported,
    /// The worker's dropped count at the last status (it counts for the
    /// whole program).
    dropped_seen: Option<u64>,
    /// When each watched call's line was last logged.
    watch_said: BTreeMap<String, i64>,
    /// The calls heard over the days (spec 61).
    book: crate::regulars::RegularsBook,
    /// The local date in view, whether it is today, and how much of its
    /// day file was read (to the last whole line): lines another program
    /// appends (a second ShellSDR, DSQrust) are followed.
    day: String,
    today: bool,
    read_to: u64,
    /// The second of the last tick, and the wall clock's local date then.
    ticked: i64,
    wall_day: String,
    /// The view.
    pub tab: Tab,
    /// Show one mode only.
    pub filter: Option<Sub>,
    pub cq_only: bool,
    pub watched_only: bool,
    /// One call's decodes only (Enter on a regular): sent by it or to it.
    pub call_only: Option<String>,
    /// Keep the newest decode selected.
    pub follow: bool,
    /// The selection in the Decodes and the Stations tab (index into the
    /// rows shown).
    pub sel: usize,
    pub st_sel: usize,
    pub b_sel: usize,
    /// Rows the list had at the last drawing (the page for PgUp/PgDn).
    pub rows: Cell<usize>,
}

impl WsjtService {
    pub fn new(
        dir: PathBuf,
        tz: TimeZone,
        location: Option<(f64, f64)>,
        prefs: Prefs,
        now: i64,
    ) -> Self {
        let mut s = Self {
            dir,
            tz,
            location,
            prefs,
            recent: VecDeque::new(),
            stations: BTreeMap::new(),
            balloons: BTreeMap::new(),
            wspr_regulars: VecDeque::new(),
            gps_cells: VecDeque::new(),
            ext_fields: BTreeMap::new(),
            channels: BTreeMap::new(),
            status: BTreeMap::new(),
            counts: BTreeMap::new(),
            dts: VecDeque::new(),
            notice: None,
            bell: false,
            reported: Reported::default(),
            dropped_seen: None,
            watch_said: BTreeMap::new(),
            book: {
                let mut b = crate::regulars::RegularsBook::new("wsjt", super::regulars::sightings);
                b.utc_hours = true;
                b
            },
            day: String::new(),
            today: true,
            read_to: 0,
            ticked: 0,
            wall_day: String::new(),
            tab: Tab::Decodes,
            filter: None,
            cq_only: false,
            watched_only: false,
            call_only: None,
            follow: true,
            sel: 0,
            st_sel: 0,
            b_sel: 0,
            rows: Cell::new(10),
        };
        s.load(now);
        s
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn set_dir(&mut self, dir: PathBuf, now: i64) {
        self.dir = dir;
        self.book.reset();
        self.wspr_regulars.clear();
        self.load(now);
    }

    pub fn location(&self) -> Option<(f64, f64)> {
        self.location
    }

    pub fn set_location(&mut self, loc: Option<(f64, f64)>) {
        self.location = loc;
    }

    pub fn prefs(&self) -> &Prefs {
        &self.prefs
    }

    pub fn set_prefs(&mut self, prefs: Prefs) {
        self.prefs = prefs;
        self.clamp();
    }

    /// Today in view, from its day file.
    fn load(&mut self, now: i64) {
        let today = self.date(now);
        self.load_day(&today, true);
    }

    /// The day `date` in view: its decodes (the last [`RECENT`]), its
    /// stations and balloons, from its day file.
    fn load_day(&mut self, date: &str, today: bool) {
        self.recent.clear();
        self.stations.clear();
        self.balloons.clear();
        self.day = date.to_string();
        self.today = today;
        self.read_to = 0;
        self.sel = 0;
        self.st_sel = 0;
        self.b_sel = 0;
        self.read_new();
        self.last();
    }

    /// Show the day `date` (`YYYY-MM-DD`), or today with None. Decoding
    /// goes on into today's file meanwhile.
    pub fn show_day(&mut self, date: Option<&str>, now: i64) {
        let today = self.date(now);
        match date {
            Some(d) if d != today => self.load_day(d, false),
            _ => self.load_day(&today, true),
        }
    }

    /// The local date in view.
    pub fn day(&self) -> &str {
        &self.day
    }

    pub fn is_today(&self) -> bool {
        self.today
    }

    /// The periodic work: at local midnight a view following that day
    /// moves to the new one (a recording's day in view stays); lines
    /// appended to the day in view are taken in.
    pub fn tick(&mut self, now: i64) {
        if now == self.ticked {
            return;
        }
        self.ticked = now;
        let d = self.date(now);
        let midnight = !self.wall_day.is_empty() && d != self.wall_day;
        if midnight && self.today && self.day == self.wall_day {
            self.load(now);
        } else {
            self.read_new();
        }
        self.wall_day = d;
    }

    /// Take in the whole lines appended to the day file in view since the
    /// last read.
    fn read_new(&mut self) {
        use std::io::{Read, Seek, SeekFrom};
        let path = self.dir.join(format!("{}.ndjson", self.day));
        let Ok(mut f) = std::fs::File::open(&path) else {
            return;
        };
        let len = f.metadata().map_or(0, |m| m.len());
        if len < self.read_to {
            // the file was replaced: read it again
            let day = self.day.clone();
            let today = self.today;
            self.load_day(&day, today);
            return;
        }
        if len == self.read_to || f.seek(SeekFrom::Start(self.read_to)).is_err() {
            return;
        }
        let mut buf = Vec::new();
        if f.take(len - self.read_to).read_to_end(&mut buf).is_err() {
            return;
        }
        let Some(end) = buf.iter().rposition(|&b| b == b'\n') else {
            return;
        };
        self.read_to += end as u64 + 1;
        let text = String::from_utf8_lossy(&buf[..end]);
        let mut any = false;
        for r in text.lines().filter_map(Record::from_line) {
            self.add_station(&r);
            self.add_balloon(&r);
            self.push(r);
            any = true;
        }
        if any && self.follow {
            self.last();
        }
    }

    fn day_path(&self, utc: i64) -> PathBuf {
        let off = time::offset_at(&self.tz, utc);
        self.dir.join(time::day_file_name(utc, off))
    }

    fn push(&mut self, r: Record) {
        if self.recent.len() >= RECENT {
            self.recent.pop_front();
            // the selection stays on its decode
            if !self.follow {
                self.sel = self.sel.saturating_sub(1);
            }
        }
        self.recent.push_back(r);
    }

    fn add_station(&mut self, r: &Record) {
        // a telemetry message's call is data, not a station
        if r.call.is_empty() || r.call.contains('<') || r.tele.is_some() {
            return;
        }
        let s = self
            .stations
            .entry(r.call.clone())
            .or_insert_with(|| Station {
                call: r.call.clone(),
                first: r.utc,
                last: r.utc,
                count: 0,
                best_snr: r.snr_db,
                grid: String::new(),
                km: None,
                subs: BTreeSet::new(),
                dials: BTreeSet::new(),
                cq: false,
            });
        s.first = s.first.min(r.utc);
        s.last = s.last.max(r.utc);
        s.count += 1;
        s.best_snr = s.best_snr.max(r.snr_db);
        if !r.grid.is_empty() {
            s.grid = r.grid.clone();
            s.km = r.km;
        }
        s.subs.insert(r.sub);
        s.dials.insert((r.dial_hz / 1000.0).round() as u64);
        s.cq |= r.cq;
    }

    /// Whether a decode concerns a watched call (from it, or to it).
    pub fn watched(&self, r: &Record) -> bool {
        self.prefs.watch.iter().any(|w| *w == r.call || *w == r.to)
    }

    /// A slot decoded: its records written and kept. `fallback_utc`: the
    /// slot's start when the receiver had no clock.
    pub fn accept(&mut self, done: &Done, origin: &Origin, fallback_utc: i64) -> Vec<Record> {
        let c = self.counts.entry(done.dial.sub).or_default();
        c.0 += done.decodes.len() as u64;
        c.1 += 1;
        let utc = done.utc.unwrap_or(fallback_utc);
        let ch = self
            .channels
            .entry((done.dial.hz.round() as u64, done.dial.sub))
            .or_default();
        ch.slots += 1;
        ch.decodes += done.decodes.len() as u64;
        ch.last = done.decodes.len() as u64;
        ch.last_utc = utc;
        ch.last_ms = done.ms;
        let mut out = Vec::new();
        for d in &done.decodes {
            let mut r = Record::from_decode(d, done.dial, utc, &origin.vfo, self.location);
            r.time_source = origin.time_source;
            r.file = origin.file.clone();
            if origin.file.is_none() && done.dial.sub.tells_clock() {
                if self.dts.len() >= DT_WINDOW {
                    self.dts.pop_front();
                }
                self.dts.push_back(r.dt_s);
            }
            self.attach_tele(&mut r);
            let path = self.day_path(r.utc);
            // following: the view goes to the decode's day (a recording's)
            let date = time::local_date(r.utc, time::offset_at(&self.tz, r.utc));
            if self.today && date != self.day {
                self.load_day(&date, true);
            }
            let wrote = std::fs::create_dir_all(&self.dir)
                .map_err(|e| e.to_string())
                .and_then(|()| append_line(&path, &r.to_line()));
            // a line written to the day in view comes back by the file
            let in_view = self.today && path == self.dir.join(format!("{}.ndjson", self.day));
            let shown_by_file = wrote.is_ok() && in_view;
            if let Err(e) = wrote {
                self.notice = Some(format!("cannot write the decode: {e}"));
            }
            let tracked = r.tele.as_ref().is_some_and(|f| f.tracked);
            let watched = self.watched(&r);
            if (watched || tracked) && self.prefs.sound {
                self.bell = true;
            }
            self.note_reported(&r, watched);
            if in_view && !shown_by_file {
                self.add_station(&r);
                self.add_balloon(&r);
                self.push(r.clone());
            }
            out.push(r);
        }
        if self.today {
            self.read_new();
        }
        if self.follow {
            self.last();
        }
        out
    }

    /// A WSPR decode's telemetry, if it carries any: a U4B basic message
    /// paired with its regular message (the tracked call's, else the one
    /// regular message in the lane 2 minutes before), or a tracked
    /// Zachtek call's message. A regular message is kept for pairing.
    fn attach_tele(&mut self, r: &mut Record) {
        let Some(dbm) = r.dbm else {
            return;
        };
        let dial = r.dial_hz.round() as u64;
        self.wspr_regulars.retain(|x| r.utc - x.0 <= REGULAR_KEEP_S);
        match tele::decode(&r.call, &r.grid, dbm) {
            Some(Telemetry::Basic { id1, id3, basic }) => {
                let ch = tele::channel_of(id1, id3, r.dial_hz, r.af_hz, r.utc);
                let (call, grid4, tracked) =
                    self.flight(ch.map(|c| c.id), tele::lane(r.af_hz), dial, r.utc - 120);
                let grid = match &grid4 {
                    Some(g) => format!("{g}{}", basic.sub),
                    None => basic.sub.clone(),
                };
                let pos = super::grid::to_lat_lon(&grid);
                r.tele = Some(Fix {
                    scheme: Scheme::U4b,
                    channel: ch.map(|c| c.id),
                    call,
                    grid,
                    lat: pos.map(|p| p.0),
                    lon: pos.map(|p| p.1),
                    alt_m: basic.alt_m,
                    temp_c: Some(basic.temp_c),
                    volt: Some(basic.volt),
                    speed_kn: Some(basic.speed_kn),
                    gps: Some(basic.gps),
                    tracked,
                    ext: None,
                });
                r.km = self.fix_km(pos);
            }
            Some(Telemetry::Extended {
                id1,
                id3,
                kind,
                slot,
                data,
            }) => self.attach_ext(r, (id1, id3), kind, slot, data),
            Some(Telemetry::Reserved { .. }) => {}
            None => {
                if r.grid.len() == 4 && !r.call.contains('<') {
                    self.wspr_regulars.push_back((
                        r.utc,
                        dial,
                        tele::lane(r.af_hz),
                        r.call.clone(),
                        r.grid.clone(),
                    ));
                }
                let zachtek = self
                    .prefs
                    .balloons
                    .iter()
                    .any(|b| b.scheme == Scheme::Zachtek && b.call == r.call);
                if zachtek && !r.grid.is_empty() {
                    let pos = super::grid::to_lat_lon(&r.grid);
                    r.tele = Some(Fix {
                        scheme: Scheme::Zachtek,
                        channel: None,
                        call: r.call.clone(),
                        grid: r.grid.clone(),
                        lat: pos.map(|p| p.0),
                        lon: pos.map(|p| p.1),
                        alt_m: tele::zachtek_alt_m(dbm),
                        temp_c: None,
                        volt: None,
                        speed_kn: None,
                        gps: None,
                        tracked: true,
                        ext: None,
                    });
                }
            }
        }
    }

    /// The flight a U4B message on channel `ch` belongs to: the followed
    /// balloon on that channel (with its locator from its regular message
    /// at `regular_utc`, same dial and lane), else the one regular message
    /// there, else none.
    fn flight(
        &self,
        ch: Option<u16>,
        lane: Option<u8>,
        dial: u64,
        regular_utc: i64,
    ) -> (String, Option<String>, bool) {
        let before: Vec<&(i64, u64, Option<u8>, String, String)> = self
            .wspr_regulars
            .iter()
            .filter(|x| x.0 == regular_utc && x.1 == dial && x.2.is_some() && x.2 == lane)
            .collect();
        let owner = ch.and_then(|c| {
            self.prefs
                .balloons
                .iter()
                .find(|b| b.scheme == Scheme::U4b && b.channel == Some(c))
        });
        match owner {
            Some(b) => {
                let g = before.iter().find(|x| x.3 == b.call).map(|x| x.4.clone());
                (b.call.clone(), g, true)
            }
            None if before.len() == 1 => (before[0].3.clone(), Some(before[0].4.clone()), false),
            None => (String::new(), None, false),
        }
    }

    /// A Traquito extended message (71.19): the flight as basic
    /// telemetry's (its regular message in slot 0 of the same window), the
    /// fields by the kind's list (Tracker's and GPS's built in, a flight's
    /// own for user-defined and vendor), GPS's cell as the position, the
    /// Tracker's sub-cell within the window's GPS cell.
    fn attach_ext(&mut self, r: &mut Record, id: (char, u8), kind: u8, slot: u8, data: u64) {
        let dial = r.dial_hz.round() as u64;
        let ch = tele::channel_of_slot(id.0, id.1, r.dial_hz, r.af_hz, r.utc, slot).map(|c| c.id);
        let start = r.utc - 120 * i64::from(slot);
        let (call, grid4, tracked) = if slot > 0 {
            self.flight(ch, tele::lane(r.af_hz), dial, start)
        } else {
            self.flight(ch, None, dial, i64::MIN)
        };
        let list = match kind {
            tele::EXT_TRACKER => Some(tele::tracker_fields()),
            tele::EXT_GPS => Some(tele::gps_fields()),
            tele::EXT_USER | tele::EXT_VENDOR => {
                self.ext_fields.get(&(call.clone(), kind)).cloned()
            }
            _ => None,
        };
        let values = list.as_ref().and_then(|l| tele::read_fields(l, data));
        let fields: Vec<ExtField> = match (&list, &values) {
            (Some(l), Some(v)) => l
                .iter()
                .zip(v)
                .map(|(f, &value)| ExtField {
                    name: f.name.clone(),
                    unit: f.unit.clone(),
                    value,
                })
                .collect(),
            _ => Vec::new(),
        };
        let get = |n: &str| fields.iter().find(|f| f.name == n).map(|f| f.value);
        self.gps_cells.retain(|x| r.utc - x.0 <= 600);
        let mut fix = Fix {
            scheme: Scheme::U4b,
            channel: ch,
            call,
            grid: grid4.unwrap_or_default(),
            lat: None,
            lon: None,
            alt_m: 0,
            temp_c: None,
            volt: None,
            speed_kn: None,
            gps: None,
            tracked,
            ext: None,
        };
        let mut pos = None;
        match kind {
            tele::EXT_GPS if !fields.is_empty() => {
                let (row, col) = (
                    get("Latitude").unwrap_or(0.0),
                    get("Longitude").unwrap_or(0.0),
                );
                let alt = (get("Altitude").unwrap_or(0.0) * 0.3048).round() as u32;
                let kn = (get("Speed").unwrap_or(0.0) * 0.868_976).round() as u32;
                pos = Some(tele::gps_position(row, col, None));
                (fix.alt_m, fix.speed_kn) = (alt, Some(kn));
                self.gps_cells
                    .push_back((start, dial, ch, row, col, alt, kn));
            }
            tele::EXT_TRACKER if !fields.is_empty() => {
                let f = get("Temp").unwrap_or(32.0);
                fix.temp_c = Some(((f - 32.0) * 5.0 / 9.0).round() as i32);
                fix.volt = get("Voltage").map(|v| (v * 100.0).round() / 100.0);
                fix.gps = get("GpsLockType").map(|t| t > 0.0);
                let cell = self
                    .gps_cells
                    .iter()
                    .rev()
                    .find(|x| x.0 == start && x.1 == dial && x.2 == ch);
                if let Some(&(_, _, _, row, col, alt, kn)) = cell {
                    let sub = (get("SubLat").unwrap_or(0.0), get("SubLng").unwrap_or(0.0));
                    pos = Some(tele::gps_position(row, col, Some(sub)));
                    (fix.alt_m, fix.speed_kn) = (alt, Some(kn));
                }
            }
            _ => {}
        }
        if let Some((la, lo)) = pos {
            // the GPS cell is about a 4-character square; the sub-cell finer
            let len = if kind == tele::EXT_TRACKER { 6 } else { 4 };
            fix.grid = super::grid::from_lat_lon(la, lo, len);
            (fix.lat, fix.lon) = (Some(la), Some(lo));
        }
        fix.ext = Some(Ext {
            kind,
            slot,
            raw: fields.is_empty().then_some(data),
            fields,
        });
        r.km = self.fix_km(pos);
        r.tele = Some(fix);
    }

    /// Read the flights' own field lists from `dir`: `<CALL>.json` for
    /// user-defined messages, `<CALL>.vendor.json` for vendor ones, each
    /// Traquito's field list. What cannot be read is said, the rest kept.
    pub fn load_ext_fields(&mut self, dir: &Path) -> Vec<String> {
        let mut notes = Vec::new();
        self.ext_fields.clear();
        let Ok(rd) = std::fs::read_dir(dir) else {
            return notes;
        };
        let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(stem) = name.strip_suffix(".json") else {
                continue;
            };
            let (call, kind) = match stem.strip_suffix(".vendor") {
                Some(c) => (c, tele::EXT_VENDOR),
                None => (stem, tele::EXT_USER),
            };
            match std::fs::read_to_string(&p)
                .map_err(|e| e.to_string())
                .and_then(|t| tele::parse_fields(&t))
            {
                Ok(f) => {
                    self.ext_fields.insert((call.to_ascii_uppercase(), kind), f);
                }
                Err(e) => notes.push(format!("{}: {e}", p.display())),
            }
        }
        if !notes.is_empty() {
            self.notice = Some(format!("field list not read: {}", notes.join("; ")));
        }
        notes
    }

    /// The flights with a field list of their own: (call, kind).
    pub fn ext_field_lists(&self) -> Vec<(String, u8)> {
        self.ext_fields.keys().cloned().collect()
    }

    fn fix_km(&self, pos: Option<(f64, f64)>) -> Option<f64> {
        let (la, lo) = self.location?;
        let (pla, plo) = pos?;
        Some(crate::dsc::geo::distance_km(la, lo, pla, plo).round())
    }

    fn add_balloon(&mut self, r: &Record) {
        let Some(f) = &r.tele else {
            return;
        };
        let km = r.km;
        let b = self.balloons.entry(f.key()).or_insert_with(|| Balloon {
            key: f.key(),
            fix: f.clone(),
            utc: r.utc,
            fixes: 0,
            snr_db: r.snr_db,
            dial_hz: r.dial_hz,
            km,
        });
        b.fixes += 1;
        if r.utc >= b.utc {
            // an extended message without a position or readings keeps the
            // balloon's last ones
            let old = std::mem::replace(&mut b.fix, f.clone());
            if b.fix.lat.is_none() && old.lat.is_some() {
                (b.fix.grid, b.fix.lat, b.fix.lon, b.fix.alt_m) =
                    (old.grid, old.lat, old.lon, old.alt_m);
            }
            b.fix.temp_c = b.fix.temp_c.or(old.temp_c);
            b.fix.volt = b.fix.volt.or(old.volt);
            b.fix.speed_kn = b.fix.speed_kn.or(old.speed_kn);
            b.fix.gps = b.fix.gps.or(old.gps);
            b.utc = r.utc;
            b.snr_db = r.snr_db;
            b.dial_hz = r.dial_hz;
            b.km = km;
        }
    }

    /// The balloons heard today, the tracked first, then the last heard.
    pub fn balloons(&self) -> Vec<&Balloon> {
        let mut v: Vec<&Balloon> = self.balloons.values().collect();
        v.sort_by(|a, b| {
            b.fix
                .tracked
                .cmp(&a.fix.tracked)
                .then(b.utc.cmp(&a.utc))
                .then(a.key.cmp(&b.key))
        });
        v
    }

    /// The tracked list as the prompt edits it, with the selected unknown
    /// balloon's entry to complete added.
    pub fn balloons_text(&self) -> String {
        let mut v: Vec<String> = self.prefs.balloons.iter().map(Tracked::text).collect();
        if self.tab == Tab::Balloons
            && let Some(b) = self.balloons().get(self.b_sel)
            && !b.fix.tracked
            && let Some(ch) = b.fix.channel
        {
            let call = if b.fix.call.is_empty() {
                "CALL"
            } else {
                &b.fix.call
            };
            v.push(format!("{call} U4B {ch}"));
        }
        v.join(", ")
    }

    /// Whether to ring the bell (a watched call heard), taken.
    /// Count a decode for the Report, with its log lines.
    fn note_reported(&mut self, r: &Record, watched: bool) {
        let n = &mut self.reported;
        match r.sub {
            Sub::Ft8 => n.ft8 += 1,
            Sub::Ft4 => n.ft4 += 1,
            Sub::Wspr => n.wspr += 1,
            s => *n.later.entry(s).or_default() += 1,
        }
        let hz = r.dial_hz.round() as u64;
        let at = time::local_time(r.utc, time::offset_at(&self.tz, r.utc));
        let hm = &at[..5];
        let dial = format!("{} {}", r.sub.name(), khz_text(r.dial_hz));
        if let Some(f) = &r.tele {
            n.fixes += 1;
            n.balloons.insert(f.key());
            if f.tracked {
                let pos = match (f.lat, f.lon) {
                    (Some(la), Some(lo)) => format!(
                        ", {:.2} {} {:.2} {}",
                        la.abs(),
                        if la < 0.0 { 'S' } else { 'N' },
                        lo.abs(),
                        if lo < 0.0 { 'W' } else { 'E' }
                    ),
                    _ => String::new(),
                };
                let what = match &f.ext {
                    Some(e) if f.lat.is_none() => e.text(),
                    _ => format!("{} {} m{pos}", f.grid, f.alt_m),
                };
                n.events.push((
                    format!("BALLOON {hm}  {} {what} on {dial} kHz", f.key()),
                    hz,
                ));
            }
        } else if !r.call.is_empty() && !r.call.contains('<') {
            n.stations.insert(r.call.clone());
        }
        if watched {
            let who = self
                .prefs
                .watch
                .iter()
                .find(|w| **w == r.call || **w == r.to)
                .cloned()
                .unwrap_or_default();
            let last = self.watch_said.get(&who).copied();
            if last.is_none_or(|t| (r.utc - t).abs() >= WATCH_MEMORY_S) {
                self.watch_said.insert(who.clone(), r.utc);
                self.reported.events.push((
                    format!("WATCH {hm}  {who} heard on {dial} kHz: {}", r.text),
                    hz,
                ));
            }
        }
    }

    /// What was accepted since the last call (the Report's tick).
    pub fn take_reported(&mut self) -> Reported {
        std::mem::take(&mut self.reported)
    }

    pub fn take_bell(&mut self) -> bool {
        std::mem::take(&mut self.bell)
    }

    pub fn set_status(&mut self, vfo: &str, st: Status) {
        // the first status sets the base: the worker's count is the
        // program's, older drops are not this service's
        if let Some(seen) = self.dropped_seen
            && st.dropped > seen
        {
            self.reported.dropped += st.dropped - seen;
        }
        self.dropped_seen = Some(self.dropped_seen.unwrap_or(0).max(st.dropped));
        self.status.insert(vfo.to_string(), st);
    }

    /// Forget the status of VFOs no longer of the type.
    pub fn keep_status(&mut self, vfos: &[String]) {
        self.status.retain(|k, _| vfos.contains(k));
    }

    pub fn status(&self, vfo: &str) -> Option<&Status> {
        self.status.get(vfo)
    }

    pub fn recent(&self) -> &VecDeque<Record> {
        &self.recent
    }

    /// The decodes the filters let through, oldest first.
    pub fn shown(&self) -> Vec<&Record> {
        self.recent
            .iter()
            .filter(|r| self.filter.is_none_or(|f| f == r.sub))
            .filter(|r| !self.cq_only || r.cq)
            .filter(|r| !self.watched_only || self.watched(r))
            .filter(|r| {
                self.call_only
                    .as_ref()
                    .is_none_or(|c| r.call == *c || r.to == *c)
            })
            .collect()
    }

    /// The stations the mode filter lets through, the last heard first.
    pub fn stations(&self) -> Vec<&Station> {
        let mut v: Vec<&Station> = self
            .stations
            .values()
            .filter(|s| self.filter.is_none_or(|f| s.subs.contains(&f)))
            .filter(|s| !self.cq_only || s.cq)
            .filter(|s| !self.watched_only || self.prefs.watch.contains(&s.call))
            .filter(|s| self.call_only.as_ref().is_none_or(|c| s.call == *c))
            .collect();
        v.sort_by(|a, b| b.last.cmp(&a.last).then(a.call.cmp(&b.call)));
        v
    }

    pub fn channel_counts(&self) -> &BTreeMap<(u64, Sub), ChannelCounts> {
        &self.channels
    }

    /// The decode selected (Decodes tab).
    pub fn selected(&self) -> Option<&Record> {
        self.shown().get(self.sel).copied()
    }

    /// The call the selection is about: the selected station, or the
    /// selected decode's caller (else whom it calls).
    pub fn selected_call(&self) -> Option<String> {
        match self.tab {
            Tab::Stations => self.stations().get(self.st_sel).map(|s| s.call.clone()),
            Tab::Decodes => self.selected().and_then(|r| {
                let c = if r.call.is_empty() { &r.to } else { &r.call };
                (!c.is_empty() && !c.contains('<')).then(|| c.clone())
            }),
            Tab::Balloons => self
                .balloons()
                .get(self.b_sel)
                .map(|b| b.fix.call.clone())
                .filter(|c| !c.is_empty()),
            Tab::Channels => None,
            Tab::Regulars => self.book.selected().map(|g| g.id().to_string()),
        }
    }

    /// Watch the call, or stop watching it; whether it is watched now.
    pub fn toggle_watch(&mut self, call: &str) -> bool {
        let c = call.to_ascii_uppercase();
        if let Some(i) = self.prefs.watch.iter().position(|w| *w == c) {
            self.prefs.watch.remove(i);
            self.clamp();
            false
        } else {
            self.prefs.watch.push(c);
            true
        }
    }

    /// Move the selection of the tab by `delta` rows (follow goes off
    /// unless it lands on the newest decode).
    pub fn move_sel(&mut self, delta: isize) {
        match self.tab {
            Tab::Decodes => {
                let n = self.shown().len();
                self.sel = (self.sel as isize)
                    .saturating_add(delta)
                    .clamp(0, n.saturating_sub(1) as isize) as usize;
                self.follow = n == 0 || self.sel + 1 == n;
            }
            Tab::Stations => {
                let n = self.stations().len();
                self.st_sel = (self.st_sel as isize)
                    .saturating_add(delta)
                    .clamp(0, n.saturating_sub(1) as isize) as usize;
            }
            Tab::Balloons => {
                let n = self.balloons().len();
                self.b_sel = (self.b_sel as isize)
                    .saturating_add(delta)
                    .clamp(0, n.saturating_sub(1) as isize) as usize;
            }
            Tab::Regulars => match delta {
                d if d <= isize::MIN / 4 => self.book.first(),
                d if d >= isize::MAX / 4 => self.book.last(),
                d => self.book.move_by(d),
            },
            Tab::Channels => {}
        }
    }

    // ── Regulars ───────────────────────────────────────────────────────

    pub fn regulars(&self) -> &crate::regulars::RegularsBook {
        &self.book
    }

    pub fn regulars_mut(&mut self) -> &mut crate::regulars::RegularsBook {
        &mut self.book
    }

    /// The local date of `now` (the day files' names).
    fn date(&self, now: i64) -> String {
        time::local_date(now, time::offset_at(&self.tz, now))
    }

    /// Enter on a regular: its decodes (sent by it or to it) on the day it
    /// was last heard, that day in view when not today, in the Decodes tab.
    /// Whether one was selected.
    pub fn open_regular(&mut self, now: i64) -> bool {
        let Some(g) = self.book.selected() else {
            return false;
        };
        let (call, day) = (g.id().to_string(), self.date(g.last));
        self.show_day(Some(&day), now);
        self.call_only = Some(call);
        self.tab = Tab::Decodes;
        self.follow = false;
        self.last();
        self.clamp();
        true
    }

    /// The call filter off, today in view again; whether it was on.
    pub fn close_call(&mut self, now: i64) -> bool {
        if self.call_only.take().is_none() {
            return false;
        }
        if !self.today {
            self.show_day(None, now);
        }
        self.follow = true;
        self.last();
        true
    }

    /// Count the days not counted yet, today again now and then (while
    /// the tab is shown).
    pub fn tick_regulars(&mut self, now: i64) {
        self.book.poll();
        self.book.set_home(self.location);
        let today = self.date(now);
        self.book.keep_fresh(&self.dir, &today, now);
    }

    pub fn next_regulars_period(&mut self, now: i64) {
        let today = self.date(now);
        self.book.next_period(&self.dir, &today, now);
    }

    /// Select the newest decode.
    pub fn last(&mut self) {
        self.sel = self.shown().len().saturating_sub(1);
    }

    /// Keep the selections inside the rows after a filter change.
    pub fn clamp(&mut self) {
        let n = self.shown().len();
        if self.follow || self.sel >= n {
            self.sel = n.saturating_sub(1);
        }
        let m = self.stations().len();
        self.st_sel = self.st_sel.min(m.saturating_sub(1));
    }

    /// The next mode filter: all, FT8, FT4, WSPR, then each later mode
    /// heard on the day (71.20), all.
    pub fn next_filter(&mut self) {
        let heard: BTreeSet<Sub> = self.recent.iter().map(|r| r.sub).collect();
        let cycle: Vec<Sub> = Sub::ALL
            .into_iter()
            .filter(|s| matches!(s, Sub::Ft8 | Sub::Ft4 | Sub::Wspr) || heard.contains(s))
            .collect();
        self.filter = match self.filter {
            None => cycle.first().copied(),
            Some(f) => cycle
                .iter()
                .position(|&s| s == f)
                .and_then(|i| cycle.get(i + 1).copied()),
        };
        self.clamp();
    }

    /// Decodes and slots since start, by mode.
    pub fn counts(&self) -> &BTreeMap<Sub, (u64, u64)> {
        &self.counts
    }

    /// The median DT of the last live FT8 / FT4 decodes (s), when there
    /// are enough of them.
    pub fn clock_dt(&self) -> Option<f64> {
        if self.dts.len() < DT_MIN {
            return None;
        }
        let mut v: Vec<f64> = self.dts.iter().copied().collect();
        v.sort_by(f64::total_cmp);
        let n = v.len();
        Some(if n % 2 == 1 {
            v[n / 2]
        } else {
            (v[n / 2 - 1] + v[n / 2]) / 2.0
        })
    }

    /// Whether the clock check says the clock is off.
    pub fn clock_off(&self) -> bool {
        self.clock_dt().is_some_and(|d| d.abs() > DT_WARN_S)
    }

    /// The last trouble (a day file not written), for the view.
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    pub fn tz(&self) -> &TimeZone {
        &self.tz
    }
}

/// Who a regular is: its locator and modes, as its decodes said.
pub fn regular_who(g: &crate::regulars::Regular) -> String {
    let grid = g.tags_of("grid:").into_iter().next().map(|(t, _)| t);
    let modes: Vec<String> = g.tags_of("mode:").into_iter().map(|(t, _)| t).collect();
    let mut v: Vec<String> = grid.into_iter().collect();
    if !modes.is_empty() {
        v.push(modes.join(" "));
    }
    if v.is_empty() {
        "(?)".into()
    } else {
        v.join("  ")
    }
}

/// The detail of the selected regular.
pub fn regular_detail_fields(svc: &WsjtService) -> Option<Vec<(String, String)>> {
    use crate::regulars::counted;
    crate::regulars::detail_fields(
        svc.regulars(),
        "Call",
        &regular_who,
        &|g| {
            let cq = g.tags_of("cq").first().map_or(0, |t| t.1);
            vec![
                ("Modes".into(), counted(g, "mode:", 3)),
                ("Locators".into(), counted(g, "grid:", 3)),
                ("Worked".into(), counted(g, "to:", 6)),
                ("CQ".into(), format!("{cq} times")),
            ]
        },
        svc.tz(),
    )
}

/// `14074`, `14095.6` (kHz, a decimal only where needed).
fn khz_text(hz: f64) -> String {
    let s = format!("{:.1}", hz / 1000.0);
    s.trim_end_matches(".0").to_string()
}

fn append_line(path: &Path, line: &str) -> Result<(), String> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    writeln!(f, "{line}").map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::wsjt::Dial;
    use crate::wsjt::worker::Decode;

    pub(crate) fn done(sub: Sub, utc: i64, texts: &[(&str, f32)]) -> Done {
        Done {
            owner: 1,
            dial: Dial::new(14_074_000.0, sub),
            period: utc / 15,
            utc: Some(utc),
            decodes: texts
                .iter()
                .map(|&(t, dt)| Decode {
                    text: t.into(),
                    af_hz: 1000.0,
                    snr_db: -10.0,
                    dt_s: dt,
                    drift_hz: None,
                    wspr: None,
                })
                .collect(),
            depth: "Normal".into(),
            ms: 100.0,
        }
    }

    pub(crate) fn live() -> Origin {
        Origin {
            vfo: "Master".into(),
            time_source: TimeSource::Wallclock,
            file: None,
        }
    }

    #[test]
    fn decodes_go_to_the_day_file_and_come_back_after_a_restart() {
        let dir = std::env::temp_dir().join(format!("ssdr-wsjt-svc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let now = 1_800_000_015;
        let mut s = WsjtService::new(
            dir.clone(),
            TimeZone::UTC,
            Some((54.69, 25.28)),
            Prefs::default(),
            now,
        );
        let recs = s.accept(
            &done(
                Sub::Ft8,
                now,
                &[("CQ DL1ABC JO62", 0.2), ("OH2XYZ DL1ABC -12", 0.1)],
            ),
            &live(),
            0,
        );
        assert_eq!(recs.len(), 2);
        assert!(recs[0].km.is_some());
        assert_eq!(s.counts()[&Sub::Ft8], (2, 1));
        let s2 = WsjtService::new(dir.clone(), TimeZone::UTC, None, Prefs::default(), now);
        let texts: Vec<&str> = s2.recent().iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["CQ DL1ABC JO62", "OH2XYZ DL1ABC -12"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_clock_check_takes_the_median_of_live_ft8_dts() {
        let dir = std::env::temp_dir().join(format!("ssdr-wsjt-dt-{}", std::process::id()));
        let mut s = WsjtService::new(dir.clone(), TimeZone::UTC, None, Prefs::default(), 0);
        let played = Origin {
            file: Some("rec.wav".into()),
            time_source: TimeSource::Filename,
            ..live()
        };
        s.accept(&done(Sub::Ft8, 15, &[("A", 3.0); 9]), &played, 0);
        assert_eq!(s.clock_dt(), None, "a recording's DTs do not count");
        s.accept(
            &done(
                Sub::Ft8,
                30,
                &[("A", 1.4), ("B", 1.6), ("C", 1.5), ("D", -0.2)],
            ),
            &live(),
            0,
        );
        assert_eq!(s.clock_dt(), None, "too few");
        s.accept(&done(Sub::Ft8, 45, &[("E", 1.5)]), &live(), 0);
        assert_eq!(s.clock_dt(), Some(1.5));
        assert!(s.clock_off());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stations_watch_and_filters() {
        let dir = std::env::temp_dir().join(format!("ssdr-wsjt-st-{}", std::process::id()));
        let prefs = Prefs {
            watch: parse_calls("ly2bos"),
            sound: true,
            ..Prefs::default()
        };
        let mut s = WsjtService::new(dir.clone(), TimeZone::UTC, None, prefs, 0);
        s.accept(
            &done(
                Sub::Ft8,
                15,
                &[("CQ DL1ABC JO62", 0.1), ("DL1ABC OH2XYZ KP20", 0.1)],
            ),
            &live(),
            0,
        );
        assert!(!s.take_bell());
        s.accept(
            &done(Sub::Ft4, 30, &[("LY2BOS DL1ABC -05", 0.1)]),
            &live(),
            0,
        );
        assert!(s.take_bell(), "a call to LY2BOS");
        assert!(!s.take_bell(), "taken");
        let st = s.stations();
        assert_eq!(
            st.iter().map(|x| x.call.as_str()).collect::<Vec<_>>(),
            ["DL1ABC", "OH2XYZ"]
        );
        assert_eq!(
            (st[0].count, st[0].grid.as_str(), st[0].cq),
            (2, "JO62", true)
        );
        assert_eq!(st[0].subs, BTreeSet::from([Sub::Ft8, Sub::Ft4]));
        assert_eq!(s.shown().len(), 3);
        assert_eq!(s.sel, 2, "follows the newest");
        s.next_filter();
        assert_eq!(s.filter, Some(Sub::Ft8));
        assert_eq!(s.shown().len(), 2);
        assert_eq!(s.sel, 1);
        s.filter = None;
        s.cq_only = true;
        s.clamp();
        assert_eq!(
            s.shown()
                .iter()
                .map(|r| r.text.as_str())
                .collect::<Vec<_>>(),
            ["CQ DL1ABC JO62"]
        );
        assert_eq!(s.stations().len(), 1);
        s.cq_only = false;
        s.watched_only = true;
        s.clamp();
        assert_eq!(s.shown().len(), 1, "the call to LY2BOS");
        s.watched_only = false;
        s.clamp();
        // moving up holds the selection; the Decodes tab watches its caller
        s.move_sel(-2);
        assert!(!s.follow);
        assert_eq!(s.selected_call().as_deref(), Some("DL1ABC"));
        assert!(s.toggle_watch("DL1ABC"));
        assert_eq!(s.prefs().watch, ["LY2BOS", "DL1ABC"]);
        assert!(!s.toggle_watch("dl1abc"));
        s.move_sel(10);
        assert!(s.follow, "back on the newest");
        let ch = s.channel_counts()[&(14_074_000, Sub::Ft4)];
        assert_eq!((ch.slots, ch.decodes, ch.last, ch.last_utc), (1, 1, 1, 30));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A WSPR slot of decodes (call, grid, dbm, tone Hz) on 20 m.
    fn wspr(utc: i64, msgs: &[(&str, &str, i32, f32)]) -> Done {
        Done {
            owner: 1,
            dial: Dial::new(14_095_600.0, Sub::Wspr),
            period: utc / 120,
            utc: Some(utc),
            decodes: msgs
                .iter()
                .map(|&(c, g, p, af)| Decode {
                    text: format!("{c} {g} {p}"),
                    af_hz: af,
                    snr_db: -20.0,
                    dt_s: 0.5,
                    drift_hz: Some(0.0),
                    wspr: Some(crate::wsjt::worker::WsprFields {
                        kind: 1,
                        call: c.into(),
                        grid: g.into(),
                        dbm: p,
                    }),
                })
                .collect(),
            depth: "Normal".into(),
            ms: 2000.0,
        }
    }

    #[test]
    fn telemetry_pairs_with_its_regular_message() {
        use crate::wsjt::tele::{Basic, Channel, encode};
        let dir = std::env::temp_dir().join(format!("ssdr-wsjt-tele-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // channel 347 on 20 m: lane 1 (1460 Hz), regular at minute 2,
        // telemetry at minute 4 (1 800 000 000 is minute 0 of a cycle)
        let ch = Channel::from_id(347).unwrap();
        let b = Basic {
            sub: "ab".into(),
            alt_m: 12_340,
            temp_c: -42,
            volt: 3.35,
            speed_kn: 18,
            gps: true,
        };
        let (tc, tg, tp) = encode(ch, &b).unwrap();
        let t0 = 1_800_000_000 + 120;
        let prefs = Prefs {
            balloons: parse_balloons("LY2BOS U4B 347").unwrap(),
            sound: true,
            ..Prefs::default()
        };
        let mut s = WsjtService::new(dir.clone(), TimeZone::UTC, Some((54.69, 25.28)), prefs, 0);
        s.accept(
            &wspr(
                t0,
                &[
                    ("LY2BOS", "KO24", 10, 1458.0),
                    ("K1ABC", "FN42", 37, 1458.0),
                ],
            ),
            &live(),
            0,
        );
        assert!(!s.take_bell());
        let recs = s.accept(&wspr(t0 + 120, &[(&tc, &tg, tp, 1461.0)]), &live(), 0);
        let f = recs[0].tele.clone().expect("a fix");
        assert_eq!(
            (f.call.as_str(), f.grid.as_str(), f.channel, f.tracked),
            ("LY2BOS", "KO24ab", Some(347), true)
        );
        assert_eq!(
            (f.alt_m, f.temp_c, f.speed_kn, f.gps),
            (12_340, Some(-42), Some(18), Some(true))
        );
        assert!(f.lat.is_some() && recs[0].km.is_some());
        // the Report: three WSPR decodes, one fix, its BALLOON line
        let n = s.take_reported();
        assert_eq!((n.wspr, n.fixes), (3, 1));
        assert_eq!(
            n.stations,
            ["K1ABC".to_string(), "LY2BOS".to_string()].into()
        );
        assert_eq!(n.balloons, ["LY2BOS".to_string()].into());
        assert_eq!(
            n.events,
            [(
                "BALLOON 08:04  LY2BOS KO24ab 12340 m, 54.06 N 24.04 E on WSPR 14095.6 kHz"
                    .to_string(),
                14_095_600
            )]
        );
        assert!(s.take_bell(), "a tracked balloon heard");
        // its line round-trips with the fix, and the telemetry call is no station
        let line = recs[0].to_line();
        assert!(line.contains("\"tele\":{\"scheme\":\"U4b\""), "{line}");
        assert_eq!(Record::from_line(&line).unwrap().tele, Some(f));
        assert!(s.stations().iter().all(|x| x.call != tc));
        let bl = s.balloons();
        assert_eq!(
            bl.iter().map(|x| x.key.as_str()).collect::<Vec<_>>(),
            ["LY2BOS"]
        );
        // untracked: the one regular message in the lane is guessed; with
        // none (or two) the balloon is `?channel`
        let mut s = WsjtService::new(dir.join("b"), TimeZone::UTC, None, Prefs::default(), 0);
        s.accept(
            &wspr(
                t0,
                &[
                    ("SP9ABC", "JO90", 10, 1462.0),
                    ("K1ABC", "FN42", 37, 1540.0),
                ],
            ),
            &live(),
            0,
        );
        let recs = s.accept(&wspr(t0 + 120, &[(&tc, &tg, tp, 1461.0)]), &live(), 0);
        let f = recs[0].tele.clone().unwrap();
        assert_eq!(
            (f.call.as_str(), f.grid.as_str(), f.tracked),
            ("SP9ABC", "JO90ab", false)
        );
        let recs = s.accept(&wspr(t0 + 720, &[(&tc, &tg, tp, 1461.0)]), &live(), 0);
        let f = recs[0].tele.clone().unwrap();
        assert_eq!(
            (f.key().as_str(), f.grid.as_str(), f.lat),
            ("?347", "ab", None)
        );
        s.tab = Tab::Balloons;
        s.b_sel = s.balloons().iter().position(|b| b.key == "?347").unwrap();
        assert_eq!(s.balloons_text(), "CALL U4B 347");
        // Zachtek: the tracked call's messages, altitude from the power
        let prefs = Prefs {
            balloons: parse_balloons("ZA1CHT zachtek").unwrap(),
            ..Prefs::default()
        };
        let mut s = WsjtService::new(dir.join("c"), TimeZone::UTC, None, prefs, 0);
        let recs = s.accept(&wspr(t0, &[("ZA1CHT", "KO24", 37, 1500.0)]), &live(), 0);
        let f = recs[0].tele.clone().unwrap();
        assert_eq!(
            (f.scheme, f.alt_m, f.grid.as_str()),
            (Scheme::Zachtek, 11_100, "KO24")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_report_gets_counts_a_watch_line_in_ten_minutes_and_the_drops() {
        let dir = std::env::temp_dir().join(format!("ssdr-wsjt-rep-{}", std::process::id()));
        let prefs = Prefs {
            watch: parse_calls("LY2BOS"),
            ..Prefs::default()
        };
        let mut s = WsjtService::new(dir.clone(), TimeZone::UTC, None, prefs, 0);
        s.accept(
            &done(
                Sub::Ft8,
                15,
                &[("CQ LY2BOS KO24", 0.1), ("CQ DL1ABC JO62", 0.1)],
            ),
            &live(),
            0,
        );
        s.accept(
            &done(Sub::Ft4, 300, &[("DL1ABC LY2BOS -05", 0.1)]),
            &live(),
            0,
        );
        s.accept(
            &done(Sub::Ft8, 615, &[("DL1ABC LY2BOS R-07", 0.1)]),
            &live(),
            0,
        );
        let n = s.take_reported();
        assert_eq!((n.ft8, n.ft4, n.wspr, n.fixes), (3, 1, 0, 0));
        assert_eq!(n.stations.len(), 2);
        let ev: Vec<&str> = n.events.iter().map(|e| e.0.as_str()).collect();
        assert_eq!(
            ev,
            [
                "WATCH 00:00  LY2BOS heard on FT8 14074 kHz: CQ LY2BOS KO24",
                "WATCH 00:10  LY2BOS heard on FT8 14074 kHz: DL1ABC LY2BOS R-07"
            ],
            "the FT4 one 5 minutes later is not logged"
        );
        assert_eq!(n.events[0].1, 14_074_000);
        assert_eq!(s.take_reported(), Reported::default(), "taken");
        // drops: the first status is the base (the worker counts for the
        // program), later rises are counted once over every VFO
        let st = |d| Status {
            dropped: d,
            ..Status::default()
        };
        s.set_status("A", st(5));
        s.set_status("A", st(7));
        s.set_status("B", st(7));
        s.set_status("B", st(8));
        assert_eq!(s.take_reported().dropped, 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn regulars_count_the_calls_over_the_days_files() {
        let dir = std::env::temp_dir().join(format!("ssdr-wsjt-reg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let day = 86_400;
        let t0 = 1_800_000_000 / day * day; // midnight UTC
        let prefs = Prefs {
            watch: parse_calls("LY2BOS"),
            ..Prefs::default()
        };
        let mut s = WsjtService::new(dir.clone(), TimeZone::UTC, None, prefs, t0);
        // LY2BOS on three days, DL1ABC on one; a telemetry-shaped call no
        for k in 0..3 {
            s.accept(
                &done(Sub::Ft8, t0 - k * day + 3600, &[("CQ LY2BOS KO24", 0.1)]),
                &live(),
                0,
            );
        }
        s.accept(
            &done(Sub::Ft4, t0 + 7200, &[("LY2BOS DL1ABC -05", 0.1)]),
            &live(),
            0,
        );
        s.tab = Tab::Regulars;
        s.tick_regulars(t0 + 7300);
        s.regulars_mut().wait();
        let b = s.regulars();
        assert_eq!(b.len(), 2);
        let g = b.row(0).unwrap();
        assert_eq!((g.id(), g.days_heard()), ("LY2BOS", 3));
        assert_eq!(s.selected_call().as_deref(), Some("LY2BOS"));
        s.move_sel(1);
        assert_eq!(s.selected_call().as_deref(), Some("DL1ABC"));
        let f = regular_detail_fields(&s).unwrap();
        let get = |k: &str| f.iter().find(|x| x.0 == k).map(|x| x.1.clone()).unwrap();
        assert_eq!(get("Call"), "DL1ABC");
        assert_eq!(get("Modes"), "FT4 (1)");
        assert_eq!(get("Worked"), "LY2BOS (1)");
        assert!(get("Hours").ends_with("UTC"), "{}", get("Hours"));
        assert!(
            crate::regulars::summary_path(&dir, "wsjt", &time::local_date(t0 - day, 0)).exists(),
            "a past day's summary is kept"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enter_on_a_regular_shows_its_decodes_on_the_day_last_heard() {
        let dir = std::env::temp_dir().join(format!("ssdr-wsjt-enter-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let day = 86_400;
        let t0 = 1_800_000_000 / day * day;
        let now = t0 + 7300;
        let mut s = WsjtService::new(dir.clone(), TimeZone::UTC, None, Prefs::default(), t0);
        let y = t0 - day + 3600;
        s.accept(
            &done(
                Sub::Ft8,
                y,
                &[
                    ("CQ SP9XYZ JO90", 0.1),
                    ("SP9XYZ DL1ABC JO62", 0.1),
                    ("CQ OH2AA KP20", 0.1),
                ],
            ),
            &live(),
            0,
        );
        s.accept(
            &done(Sub::Ft8, t0 + 3600, &[("CQ DL1ABC JO62", 0.1)]),
            &live(),
            0,
        );
        s.tab = Tab::Regulars;
        s.tick_regulars(now);
        s.regulars_mut().wait();
        while s.selected_call().as_deref() != Some("SP9XYZ") {
            s.move_sel(1);
        }
        assert!(s.open_regular(now));
        assert_eq!(s.tab, Tab::Decodes);
        assert_eq!(s.day(), time::local_date(y, 0), "the day last heard");
        assert!(!s.is_today());
        let texts: Vec<&str> = s.shown().iter().map(|r| r.text.as_str()).collect();
        assert_eq!(
            texts,
            ["CQ SP9XYZ JO90", "SP9XYZ DL1ABC JO62"],
            "by it and to it"
        );
        assert!(s.close_call(now));
        assert!(s.is_today());
        let texts: Vec<&str> = s.shown().iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["CQ DL1ABC JO62"]);
        assert!(!s.close_call(now), "already off");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_day_file_is_followed_and_other_days_can_be_viewed() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("ssdr-wsjt-follow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let day = 86_400;
        let t0 = 1_800_000_000 / day * day;
        let mut s = WsjtService::new(dir.clone(), TimeZone::UTC, None, Prefs::default(), t0 + 60);
        s.accept(
            &done(Sub::Ft8, t0 + 15, &[("CQ DL1ABC JO62", 0.1)]),
            &live(),
            0,
        );
        assert_eq!(s.recent().len(), 1, "our own line comes back once");
        // another program appends a line and half of the next
        let path = dir.join(format!("{}.ndjson", s.day()));
        let other = s.recent()[0].to_line().replace("DL1ABC", "OH2XYZ");
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        write!(f, "{other}\n{}", &other[..20]).unwrap();
        s.tick(t0 + 61);
        assert_eq!(s.recent().len(), 2);
        assert!(s.stations().iter().any(|x| x.call == "OH2XYZ"));
        writeln!(f, "{}", &other[20..]).unwrap();
        s.tick(t0 + 61);
        assert_eq!(s.recent().len(), 2, "one tick a second");
        s.tick(t0 + 62);
        assert_eq!(s.recent().len(), 3, "the rest of the line");
        assert_eq!(
            s.take_reported().ft8,
            1,
            "only our own decodes are reported"
        );
        // yesterday: nothing there; decoding goes on into today's file
        let yesterday = time::local_date(t0 - day, 0);
        s.show_day(Some(&yesterday), t0 + 63);
        assert!(!s.is_today() && s.recent().is_empty());
        s.accept(
            &done(Sub::Ft8, t0 + 75, &[("CQ SP9ABC KO00", 0.1)]),
            &live(),
            0,
        );
        assert!(s.recent().is_empty(), "not in the day in view");
        s.show_day(None, t0 + 80);
        assert!(s.is_today());
        assert_eq!(s.recent().len(), 4);
        // midnight: the view of today moves on
        s.tick(t0 + day - 1);
        s.tick(t0 + day + 1);
        assert_eq!(s.day(), time::local_date(t0 + day, 0));
        assert!(s.recent().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extended_telemetry_is_read_in_its_window() {
        use crate::wsjt::tele::{
            Channel, EXT_GPS, EXT_TRACKER, EXT_USER, encode_extended, gps_fields, pack_fields,
            tracker_fields,
        };
        let dir = std::env::temp_dir().join(format!("ssdr-wsjt-ext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("defs")).unwrap();
        std::fs::write(
            dir.join("defs/LY2BOS.json"),
            r#"[{"name":"Pressure","unit":"hPa","lowValue":0,"highValue":1100,"stepSize":1}]"#,
        )
        .unwrap();
        std::fs::write(dir.join("defs/BAD.vendor.json"), "{").unwrap();
        // channel 347 on 20 m: lane 1, the window starts at minute 2
        let ch = Channel::from_id(347).unwrap();
        let t0 = 1_800_000_000 + 120;
        let prefs = Prefs {
            balloons: parse_balloons("LY2BOS U4B 347").unwrap(),
            ..Prefs::default()
        };
        let mut s = WsjtService::new(dir.join("d"), TimeZone::UTC, Some((54.69, 25.28)), prefs, 0);
        let notes = s.load_ext_fields(&dir.join("defs"));
        assert!(
            notes.len() == 1 && notes[0].contains("BAD.vendor.json"),
            "{notes:?}"
        );
        assert_eq!(s.ext_field_lists(), [("LY2BOS".to_string(), EXT_USER)]);
        s.accept(&wspr(t0, &[("LY2BOS", "KO24", 10, 1458.0)]), &live(), 0);
        // GPS in slot 2: row 103, column 144 (about 56 N 24 E), 30 000 ft, 20 mph
        let n = pack_fields(&gps_fields(), &[103.0, 144.0, 30_000.0, 20.0]);
        let (c, g, p) = encode_extended(ch, EXT_GPS, 2, n).unwrap();
        let recs = s.accept(&wspr(t0 + 240, &[(&c, &g, p, 1461.0)]), &live(), 0);
        let f = recs[0].tele.clone().unwrap();
        assert_eq!(
            (f.call.as_str(), f.tracked, f.alt_m, f.speed_kn),
            ("LY2BOS", true, 9144, Some(17))
        );
        assert_eq!(f.grid.len(), 4);
        assert!(f.lat.is_some() && recs[0].km.is_some());
        assert_eq!(f.ext.as_ref().unwrap().fields.len(), 4);
        // Tracker in slot 3: 59 F (steps of 8 above 40: 56 F, 13 °C), 3.88 V,
        // the sub-cell refines the GPS cell
        let n = pack_fields(&tracker_fields(), &[7.0, 59.0, 3.88, 1.0, 2.0, 0.0, 33.0]);
        let (c, g, p) = encode_extended(ch, EXT_TRACKER, 3, n).unwrap();
        let recs = s.accept(&wspr(t0 + 360, &[(&c, &g, p, 1461.0)]), &live(), 0);
        let t = recs[0].tele.clone().unwrap();
        assert_eq!(
            (t.temp_c, t.volt, t.gps, t.alt_m),
            (Some(13), Some(3.88), Some(true), 9144)
        );
        assert!(
            t.lat.unwrap() < f.lat.unwrap() && t.lon.unwrap() > f.lon.unwrap(),
            "the cell's south-east corner"
        );
        assert_eq!(t.grid.len(), 6);
        // user-defined in slot 4 with the flight's own list
        let (c, g, p) = encode_extended(ch, EXT_USER, 4, 1013).unwrap();
        let recs = s.accept(&wspr(t0 + 480, &[(&c, &g, p, 1461.0)]), &live(), 0);
        let u = recs[0].tele.clone().unwrap();
        let e = u.ext.clone().unwrap();
        assert_eq!(e.text(), "user-defined slot 4: Pressure 1013 hPa");
        assert!(u.lat.is_none());
        // the balloon keeps its position and readings; the line round-trips
        let b = s.balloons()[0].clone();
        assert_eq!(
            (b.fix.grid.as_str(), b.fix.alt_m, b.fix.temp_c),
            (t.grid.as_str(), 9144, Some(13))
        );
        assert_eq!(b.fixes, 3);
        assert_eq!(Record::from_line(&recs[0].to_line()).unwrap().tele, Some(u));
        let ev = s.take_reported().events;
        assert!(
            ev.iter().any(|e| e
                .0
                .contains("LY2BOS user-defined slot 4: Pressure 1013 hPa")),
            "{ev:?}"
        );
        // a flight without a list keeps the number
        let mut s = WsjtService::new(dir.join("e"), TimeZone::UTC, None, Prefs::default(), 0);
        let (c, g, p) = encode_extended(ch, EXT_USER, 4, 1013).unwrap();
        let recs = s.accept(&wspr(t0 + 480, &[(&c, &g, p, 1461.0)]), &live(), 0);
        let e = recs[0].tele.clone().unwrap().ext.unwrap();
        assert_eq!((e.raw, e.fields.len()), (Some(1013), 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_tracked_list_parses_or_says_why_not() {
        let b = parse_balloons("ly2bos u4b 347; SP9ABC Zachtek,").unwrap();
        assert_eq!(
            b.iter().map(Tracked::text).collect::<Vec<_>>(),
            ["LY2BOS U4B 347", "SP9ABC Zachtek"]
        );
        assert!(
            parse_balloons("LY2BOS U4B")
                .unwrap_err()
                .contains("channel")
        );
        assert!(
            parse_balloons("LY2BOS U4B 600")
                .unwrap_err()
                .contains("0 to 599")
        );
        assert!(parse_balloons("LY2BOS habhub").is_err());
        assert!(
            parse_balloons("CALL U4B 3")
                .unwrap_err()
                .contains("call first"),
            "the placeholder"
        );
        assert!(parse_balloons("? U4B 3").is_err());
    }

    #[test]
    fn prefs_round_trip_through_the_settings() {
        let p = Prefs {
            watch: parse_calls(" dl1abc;LY2BOS dl1abc,"),
            sound: false,
            balloons: parse_balloons("LY2BOS U4B 347, ZA1CHT Zachtek").unwrap(),
        };
        assert_eq!(p.watch, ["DL1ABC", "LY2BOS"]);
        let mut s = Settings::new();
        p.write_to(&mut s);
        assert_eq!(Prefs::from_settings(&s), p);
        assert!(
            Prefs::from_settings(&Settings::new()).sound,
            "the bell is on by default"
        );
    }
}
