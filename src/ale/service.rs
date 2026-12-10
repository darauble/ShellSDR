//! The ALE message service (spec 60.4 to 60.7, step 60.9-5): one for every
//! ALE VFO, as HFDL's. The calls the receivers hear become records, a line
//! each in the day file `<dir>/YYYY-MM-DD.ndjson` (local date, `"mode":"ale"`;
//! always written, the type's Native recording); the list shows the day
//! file, so it follows what another program (DSQrust, a second copy)
//! appends, and turns to the new day at midnight. Who the addresses are
//! comes from the lists (`ale::lists`), resolved when a call is written and
//! again when it is read. A watched address heard raises the banner, the
//! bell and a desktop notification, as HFDL's watched aircraft.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use serde_json::Value;

use super::call::Kind;
use super::lists::{self, Lists, Updated};
use super::record::{Record, StationRef};
use super::rx::{Channel, ChannelStatus, RxCall};
use crate::dsc::record::TimeSource;
use crate::dsc::time::{self, TimeZone};
use crate::vfo::types::Settings;

/// The menus' settings, kept in the ALE VFO's settings.
#[derive(Debug, Clone, PartialEq)]
pub struct AlePrefs {
    /// The networks switched off, by name.
    pub networks_off: Vec<String>,
    /// The addresses watched.
    pub watch: Vec<String>,
    /// Soundings shown in the list (they are always kept).
    pub soundings: bool,
    pub alert_sound: bool,
    pub notifications: bool,
}

impl Default for AlePrefs {
    fn default() -> Self {
        Self {
            networks_off: Vec::new(),
            watch: Vec::new(),
            soundings: true,
            alert_sound: true,
            notifications: true,
        }
    }
}

fn words(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

impl AlePrefs {
    pub fn from_settings(s: &Settings) -> Self {
        let d = Self::default();
        let b = |k: &str, v: bool| s.get(k).and_then(Value::as_bool).unwrap_or(v);
        let t = |k: &str| {
            s.get(k)
                .and_then(Value::as_str)
                .map(words)
                .unwrap_or_default()
        };
        Self {
            networks_off: t("networks_off"),
            watch: t("watch"),
            soundings: b("show_soundings", d.soundings),
            alert_sound: b("alert_sound", d.alert_sound),
            notifications: b("notifications", d.notifications),
        }
    }

    pub fn write_to(&self, s: &mut Settings) {
        s.insert("networks_off".into(), self.networks_off.join(",").into());
        s.insert("watch".into(), self.watch.join(",").into());
        s.insert("show_soundings".into(), self.soundings.into());
        s.insert("alert_sound".into(), self.alert_sound.into());
        s.insert("notifications".into(), self.notifications.into());
    }

    pub fn watched(&self, address: &str) -> bool {
        !address.is_empty() && self.watch.iter().any(|w| w.eq_ignore_ascii_case(address))
    }
}

/// The view's tabs (F3 cycles; Regulars with `r`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Calls,
    Stations,
    Networks,
    Channels,
    Regulars,
}

impl Tab {
    pub fn next(self) -> Tab {
        match self {
            Tab::Calls => Tab::Stations,
            Tab::Stations => Tab::Networks,
            Tab::Networks => Tab::Channels,
            Tab::Channels | Tab::Regulars => Tab::Calls,
        }
    }
}

/// A call of the list: its record, resolved with the lists of now.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub rec: Record,
    /// Its local offset (s) at the time, for the times shown.
    pub off: i32,
    pub watched: bool,
}

/// A channel of the box: what its VFO's receiver reports and what was heard
/// on it today.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChannelInfo {
    pub vfo: String,
    pub channel: Option<Channel>,
    pub net: String,
    pub busy: Option<Kind>,
    pub level_db: f32,
    pub calls: u32,
    pub last: Option<i64>,
    /// Calls by local hour today (the Channels view).
    pub hours: [u32; 24],
}

/// A station heard today (the Stations view).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StationRow {
    pub address: String,
    pub st: Option<StationRef>,
    pub heard: u32,
    pub soundings: u32,
    pub last: i64,
    pub last_off: i32,
    pub channels: BTreeSet<String>,
    pub snr_db: f32,
    pub watched: bool,
}

/// A network (the Networks view).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NetworkRow {
    pub name: String,
    pub what: String,
    pub on: bool,
    pub channels: usize,
    pub in_span: usize,
    pub heard: u32,
    pub last: Option<i64>,
    pub date: String,
}

/// A watched address heard: the banner.
#[derive(Debug, Clone, PartialEq)]
pub struct Alert {
    pub summary: String,
    pub utc: i64,
}

/// A call from a receiver, as the app hands it over: the VFO, when it began
/// (UTC s) and how the time is known.
#[derive(Debug, Clone)]
pub struct Heard {
    pub call: RxCall,
    pub vfo: String,
    pub utc: f64,
    pub time_source: TimeSource,
    pub file: Option<String>,
}

fn desktop_notify(summary: &str, body: &str, critical: bool) {
    let _ = crate::dsc::notify::desktop(summary, body, critical);
}

fn chan_key(c: &Channel) -> (i64, bool) {
    ((c.khz * 10.0).round() as i64, c.lsb)
}

/// The service.
pub struct AleService {
    dir: PathBuf,
    tz: TimeZone,
    prefs: AlePrefs,
    location: Option<(f64, f64)>,
    lists: Lists,
    updating: Option<Receiver<Vec<Updated>>>,
    entries: Vec<Entry>,
    rows: Vec<usize>,
    selected: Option<usize>,
    follow: bool,
    query: String,
    kind: Option<Kind>,
    amd_only: bool,
    watched_only: bool,
    day: String,
    today: bool,
    offset: u64,
    clock: f64,
    /// The decoded channels by VFO and channel.
    channels: BTreeMap<(String, (i64, bool)), ChannelInfo>,
    alert: Option<Alert>,
    bell: bool,
    notifier: fn(&str, &str, bool),
    notice: Option<String>,
    pub tab: Tab,
    pub st_sel: usize,
    pub net_sel: usize,
    pub ch_sel: usize,
    regulars: crate::regulars::RegularsBook,
    /// What was accepted since the Report last asked (60.7).
    reported: Reported,
}

/// The calls accepted since the Report last asked (spec 60.7).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reported {
    /// Every call, and of them soundings, AMD texts, LQA reports.
    pub calls: u64,
    pub soundings: u64,
    pub amd: u64,
    pub lqa: u64,
    /// Addresses heard calling, and the channels (kHz, `11226.0`) calls
    /// were heard on.
    pub stations: BTreeSet<String>,
    pub channels: BTreeSet<String>,
    /// Lines for the log: a watched address heard (`WATCH ...`) and each
    /// AMD text, with the channel's frequency (Hz).
    pub events: Vec<(String, u64)>,
}

impl AleService {
    /// The service for `dir`, viewing the local day of `now`.
    pub fn new(
        dir: PathBuf,
        tz: TimeZone,
        prefs: AlePrefs,
        location: Option<(f64, f64)>,
        now: i64,
    ) -> Self {
        let lists = Lists::load(&dir);
        let mut s = Self {
            day: String::new(),
            dir,
            tz,
            prefs,
            location,
            lists,
            updating: None,
            entries: Vec::new(),
            rows: Vec::new(),
            selected: None,
            follow: true,
            query: String::new(),
            kind: None,
            amd_only: false,
            watched_only: false,
            today: true,
            offset: 0,
            clock: now as f64,
            channels: BTreeMap::new(),
            alert: None,
            bell: false,
            notifier: desktop_notify,
            notice: None,
            tab: Tab::Calls,
            st_sel: 0,
            net_sel: 0,
            ch_sel: 0,
            regulars: crate::regulars::RegularsBook::new("ale", super::regulars::sightings),
            reported: Reported::default(),
        };
        if let Some(e) = s.lists.errors.first() {
            s.notice = Some(format!("lists: {e}"));
        }
        s.day = s.date(now);
        s.load();
        s
    }

    /// Replace the desktop notifier (tests).
    pub fn set_notifier(&mut self, f: fn(&str, &str, bool)) {
        self.notifier = f;
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn tz(&self) -> &TimeZone {
        &self.tz
    }

    pub fn set_dir(&mut self, dir: PathBuf, now: i64) {
        self.dir = dir;
        self.lists = Lists::load(&self.dir);
        self.regulars.reset();
        self.day = self.date(now);
        self.today = true;
        self.load();
    }

    pub fn prefs(&self) -> &AlePrefs {
        &self.prefs
    }

    pub fn set_prefs(&mut self, prefs: AlePrefs) {
        self.prefs = prefs;
        for e in &mut self.entries {
            e.watched = watched(&self.prefs, &e.rec);
        }
        self.refilter();
    }

    pub fn location(&self) -> Option<(f64, f64)> {
        self.location
    }

    pub fn set_location(&mut self, loc: Option<(f64, f64)>) {
        self.location = loc;
        self.resolve_all();
    }

    pub fn lists(&self) -> &Lists {
        &self.lists
    }

    fn offset_at(&self, utc: i64) -> i32 {
        time::offset_at(&self.tz, utc)
    }

    fn date(&self, utc: i64) -> String {
        time::local_date(utc, self.offset_at(utc))
    }

    pub fn day(&self) -> &str {
        &self.day
    }

    pub fn is_today(&self) -> bool {
        self.today
    }

    fn day_file(&self) -> PathBuf {
        self.dir.join(format!("{}.ndjson", self.day))
    }

    /// The reception clock (UTC s): the recording's time during playback.
    pub fn set_clock(&mut self, t: f64) {
        self.clock = t;
        let t = t.floor() as i64;
        if self.today && self.date(t) != self.day {
            self.day = self.date(t);
            self.load();
        }
    }

    pub fn clock(&self, wall: f64) -> f64 {
        if self.clock > 0.0 { self.clock } else { wall }
    }

    // ── the networks and channels ──────────────────────────────────────

    /// The channels of the networks switched on (the user's own among
    /// them), each with its network's sideband.
    pub fn wanted_channels(&self) -> Vec<Channel> {
        let mut v: Vec<Channel> = self
            .lists
            .nets
            .iter()
            .filter(|n| !self.off(&n.name))
            .flat_map(|n| {
                let lsb = n.sideband.eq_ignore_ascii_case("lsb");
                n.channels.iter().map(move |c| Channel { khz: c.khz, lsb })
            })
            .collect();
        v.sort_by(|a, b| a.khz.total_cmp(&b.khz).then(a.lsb.cmp(&b.lsb)));
        v.dedup();
        v
    }

    fn off(&self, net: &str) -> bool {
        self.prefs.networks_off.iter().any(|n| n == net)
    }

    /// The first network switched on with a channel at `khz` (`(own)` for
    /// the user's), else empty.
    pub fn network_at(&self, khz: f64) -> String {
        self.lists
            .networks_at(khz)
            .into_iter()
            .find(|n| !self.off(&n.name))
            .map(|n| {
                if n.name == "Own" {
                    "(own)".to_string()
                } else {
                    n.name.clone()
                }
            })
            .unwrap_or_default()
    }

    /// The channels each VFO decodes, as the app chose them; their counts
    /// and states are kept for the channels still there.
    pub fn set_channels(&mut self, chosen: &[(String, Channel)]) {
        let mut next = BTreeMap::new();
        for (vfo, c) in chosen {
            let key = (vfo.clone(), chan_key(c));
            let mut info = self.channels.remove(&key).unwrap_or_default();
            info.vfo = vfo.clone();
            info.channel = Some(*c);
            info.net = self.network_at(c.khz);
            next.insert(key, info);
        }
        self.channels = next;
        self.count_channels();
    }

    pub fn channels(&self) -> impl Iterator<Item = &ChannelInfo> {
        self.channels.values()
    }

    pub fn channel_count(&self) -> usize {
        self.channels.len()
    }

    /// A VFO's receiver reports its channels.
    pub fn set_status(&mut self, vfo: &str, status: Vec<ChannelStatus>) {
        for s in status {
            if let Some(i) = self
                .channels
                .get_mut(&(vfo.to_string(), chan_key(&s.channel)))
            {
                i.busy = s.busy;
                i.level_db = s.level_db;
            }
        }
    }

    /// Today's calls of each channel, from the list.
    fn count_channels(&mut self) {
        for i in self.channels.values_mut() {
            i.calls = 0;
            i.last = None;
            i.hours = [0; 24];
        }
        for e in &self.entries {
            for i in self.channels.values_mut() {
                if i.channel.is_some_and(|c| (c.khz - e.rec.khz).abs() < 0.05) {
                    i.calls += 1;
                    i.last = i.last.max(Some(e.rec.utc));
                    let h = time::civil(e.rec.utc + i64::from(e.off)).hour as usize;
                    i.hours[h.min(23)] += 1;
                }
            }
        }
    }

    // ── calls in ───────────────────────────────────────────────────────

    /// Who the call's addresses are, with the lists of now.
    fn resolve(&self, r: &mut Record) {
        r.from_st = (!r.from.is_empty())
            .then(|| self.lists.resolve(&r.from, r.khz, self.location))
            .flatten();
        r.to_st =
            r.to.iter()
                .filter_map(|a| self.lists.resolve(a, r.khz, self.location))
                .collect();
    }

    fn resolve_all(&mut self) {
        let mut entries = std::mem::take(&mut self.entries);
        for e in &mut entries {
            self.resolve(&mut e.rec);
        }
        self.entries = entries;
    }

    /// Calls from the receivers: each written to its day file (and so into
    /// the list), a watched address raising the alert. `now` is the wall
    /// clock (UTC s).
    pub fn accept(&mut self, heard: Vec<Heard>, now: i64) {
        for h in heard {
            let rate = super::modem::RATE;
            let utc0 = h.utc - h.call.call.start as f64 / rate;
            let mut r = Record::from_call(
                &h.call.call,
                utc0,
                rate,
                h.call.channel.khz,
                &h.vfo,
                &format!("ALE {:.1} kHz", h.call.channel.khz),
            );
            r.time_source = h.time_source;
            r.file = h.file.clone();
            r.rx = self.location;
            self.resolve(&mut r);
            self.count_reported(&r);
            let line = r.to_line();
            let off = self.offset_at(r.utc);
            let path = self.dir.join(time::day_file_name(r.utc, off));
            let wrote = std::fs::create_dir_all(&self.dir)
                .map_err(|e| e.to_string())
                .and_then(|()| append_line(&path, &line));
            if let Err(e) = wrote {
                self.notice = Some(format!("cannot write the call: {e}"));
                // still shown, if it is of the day in view
                if self.today && self.date(r.utc) == self.day {
                    self.insert(r.clone());
                }
            }
            self.watch(&r);
            if self.today && self.date(r.utc) == self.day {
                self.follow_file();
                self.count_channels();
                if self.follow {
                    self.last();
                }
            }
        }
        let _ = now;
    }

    /// Count an accepted call for the Report.
    fn count_reported(&mut self, r: &Record) {
        let rep = &mut self.reported;
        rep.calls += 1;
        match r.kind {
            Kind::Sound => rep.soundings += 1,
            Kind::Amd => rep.amd += 1,
            Kind::Lqa => rep.lqa += 1,
            Kind::Call | Kind::Other => {}
        }
        if !r.from.is_empty() {
            rep.stations.insert(r.from.clone());
        }
        rep.channels.insert(format!("{:.1}", r.khz));
        let hz = (r.khz * 1000.0).round() as u64;
        for text in &r.amd {
            let to = if r.to.is_empty() {
                String::new()
            } else {
                format!(" to {}", r.to.join(","))
            };
            rep.events.push((
                format!("AMD from {}{to} on {:.1} kHz: {text}", r.from, r.khz),
                hz,
            ));
        }
    }

    /// What was accepted since the Report last asked.
    pub fn take_reported(&mut self) -> Reported {
        std::mem::take(&mut self.reported)
    }

    fn watch(&mut self, r: &Record) {
        let addr = std::iter::once(&r.from)
            .chain(&r.to)
            .find(|a| self.prefs.watched(a));
        let Some(a) = addr else {
            return;
        };
        let st = if *a == r.from {
            r.from_st.as_ref()
        } else {
            r.to_st.iter().find(|s| s.address == *a)
        };
        let who = st
            .map(|s| {
                [s.net.as_str(), s.place.as_str(), s.who.as_str()]
                    .iter()
                    .filter(|x| !x.is_empty())
                    .take(2)
                    .copied()
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|s| !s.is_empty())
            .map(|s| format!(" ({s})"))
            .unwrap_or_default();
        let summary = format!(
            "WATCH {}  {a} heard on {:.1} kHz{who}",
            time::local_time(r.utc, self.offset_at(r.utc)),
            r.khz
        );
        if self.prefs.alert_sound {
            self.bell = true;
        }
        if self.prefs.notifications {
            (self.notifier)(&format!("ALE: {a} heard"), &summary, false);
        }
        self.reported
            .events
            .push((summary.clone(), (r.khz * 1000.0).round() as u64));
        self.alert = Some(Alert {
            summary,
            utc: r.utc,
        });
    }

    pub fn alert(&self) -> Option<&Alert> {
        self.alert.as_ref()
    }

    pub fn acknowledge_alert(&mut self) {
        self.alert = None;
    }

    /// Whether to ring the bell (once per alert).
    pub fn take_bell(&mut self) -> bool {
        std::mem::take(&mut self.bell)
    }

    pub fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }

    // ── the day file ───────────────────────────────────────────────────

    fn entry(&self, mut rec: Record) -> Entry {
        self.resolve(&mut rec);
        Entry {
            off: self.offset_at(rec.utc),
            watched: watched(&self.prefs, &rec),
            rec,
        }
    }

    fn insert(&mut self, rec: Record) {
        let e = self.entry(rec);
        let pos = self.entries.partition_point(|o| o.rec.utc <= e.rec.utc);
        self.entries.insert(pos, e);
        self.refilter();
    }

    /// Read the day in view again.
    fn load(&mut self) {
        self.entries.clear();
        self.offset = 0;
        self.selected = None;
        self.follow_file();
        self.count_channels();
        if self.follow {
            self.last();
        }
    }

    /// Read the whole lines appended to the day file since the last read;
    /// whether any call came.
    fn follow_file(&mut self) -> bool {
        let Ok(mut f) = std::fs::File::open(self.day_file()) else {
            self.refilter();
            return false;
        };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.offset {
            self.entries.clear();
            self.offset = 0;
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
        let mut added = Vec::new();
        for line in bytes[..end].split(|&b| b == b'\n') {
            if let Some(r) = std::str::from_utf8(line).ok().and_then(Record::from_line) {
                added.push(self.entry(r));
            }
        }
        let any = !added.is_empty();
        for e in added {
            let pos = self.entries.partition_point(|o| o.rec.utc <= e.rec.utc);
            self.entries.insert(pos, e);
        }
        self.refilter();
        any
    }

    /// The periodic work (about once a second): lines another program
    /// appended, the new day at midnight, an `[Update]` finished.
    pub fn tick(&mut self, now: i64) {
        if self.today {
            if self.date(now) != self.day && self.date(self.clock as i64) != self.day {
                self.clock = now as f64;
                self.day = self.date(now);
                self.load();
            } else if self.follow_file() {
                self.count_channels();
                if self.follow {
                    self.last();
                }
            }
        }
        self.poll_update();
    }

    /// Another day (`YYYY-MM-DD`), or today's again with None.
    pub fn show_day(&mut self, date: Option<&str>, now: i64) {
        match date {
            Some(d) => {
                self.day = d.to_string();
                self.today = d == self.date(now);
            }
            None => {
                self.day = self.date(now);
                self.today = true;
            }
        }
        self.load();
    }

    // ── the list ───────────────────────────────────────────────────────

    fn passes(&self, e: &Entry) -> bool {
        let r = &e.rec;
        if !self.prefs.soundings && r.kind == Kind::Sound && self.kind != Some(Kind::Sound) {
            return false;
        }
        if self.kind.is_some_and(|k| k != r.kind)
            || (self.amd_only && r.amd.is_empty())
            || (self.watched_only && !e.watched)
        {
            return false;
        }
        if self.query.is_empty() {
            return true;
        }
        let hay = search_text(r).to_ascii_uppercase();
        self.query
            .split_whitespace()
            .all(|w| hay.contains(&w.to_ascii_uppercase()))
    }

    fn refilter(&mut self) {
        let keep = self.selected.and_then(|s| self.rows.get(s).copied());
        self.rows = (0..self.entries.len())
            .filter(|&i| self.passes(&self.entries[i]))
            .collect();
        self.selected = match keep {
            Some(i) => self
                .rows
                .iter()
                .position(|&r| r >= i)
                .or_else(|| self.rows.len().checked_sub(1)),
            None => None,
        };
        if self.follow {
            self.selected = self.rows.len().checked_sub(1);
        }
    }

    /// Calls in view.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Calls of the day, every kind.
    pub fn total(&self) -> usize {
        self.entries.len()
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn row(&self, i: usize) -> Option<&Entry> {
        self.rows.get(i).map(|&j| &self.entries[j])
    }

    pub fn selected_row(&self) -> Option<usize> {
        self.selected
    }

    pub fn selected_entry(&self) -> Option<&Entry> {
        self.selected.and_then(|s| self.row(s))
    }

    pub fn select_row(&mut self, row: usize) {
        if row < self.rows.len() {
            self.selected = Some(row);
            self.follow = row + 1 == self.rows.len();
        }
    }

    pub fn move_by(&mut self, d: isize) {
        if self.rows.is_empty() {
            return;
        }
        let cur = self.selected.unwrap_or(self.rows.len() - 1) as isize;
        let to = (cur + d).clamp(0, self.rows.len() as isize - 1) as usize;
        self.select_row(to);
    }

    pub fn first(&mut self) {
        self.select_row(0);
    }

    pub fn last(&mut self) {
        if let Some(n) = self.rows.len().checked_sub(1) {
            self.selected = Some(n);
        }
    }

    pub fn follow(&self) -> bool {
        self.follow
    }

    pub fn set_follow(&mut self, on: bool) {
        self.follow = on;
        if on {
            self.last();
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn set_query(&mut self, q: &str) {
        self.query = q.trim().to_string();
        self.refilter();
    }

    pub fn kind_filter(&self) -> Option<Kind> {
        self.kind
    }

    /// The kind filter: all, then each kind in turn.
    pub fn next_kind_filter(&mut self) {
        self.kind = match self.kind {
            None => Some(Kind::Sound),
            Some(Kind::Sound) => Some(Kind::Call),
            Some(Kind::Call) => Some(Kind::Amd),
            Some(Kind::Amd) => Some(Kind::Lqa),
            Some(Kind::Lqa) => Some(Kind::Other),
            Some(Kind::Other) => None,
        };
        self.refilter();
    }

    pub fn amd_only(&self) -> bool {
        self.amd_only
    }

    pub fn set_amd_only(&mut self, on: bool) {
        self.amd_only = on;
        self.refilter();
    }

    pub fn watched_only(&self) -> bool {
        self.watched_only
    }

    pub fn set_watched_only(&mut self, on: bool) {
        self.watched_only = on;
        self.refilter();
    }

    pub fn clear_filters(&mut self) {
        self.query.clear();
        self.kind = None;
        self.amd_only = false;
        self.watched_only = false;
        self.refilter();
    }

    /// Calls of each kind today: (all, soundings, AMD).
    pub fn counts(&self) -> (usize, usize, usize) {
        let s = self
            .entries
            .iter()
            .filter(|e| e.rec.kind == Kind::Sound)
            .count();
        let a = self
            .entries
            .iter()
            .filter(|e| !e.rec.amd.is_empty())
            .count();
        (self.entries.len(), s, a)
    }

    // ── stations and networks ──────────────────────────────────────────

    /// The stations heard on the day in view (callers), the last heard
    /// first.
    pub fn stations(&self) -> Vec<StationRow> {
        let mut by: BTreeMap<&str, StationRow> = BTreeMap::new();
        for e in &self.entries {
            let r = &e.rec;
            if r.from.is_empty() {
                continue;
            }
            let s = by.entry(r.from.as_str()).or_insert_with(|| StationRow {
                address: r.from.clone(),
                watched: self.prefs.watched(&r.from),
                ..StationRow::default()
            });
            s.heard += 1;
            if r.kind == Kind::Sound {
                s.soundings += 1;
            }
            if r.utc >= s.last {
                s.last = r.utc;
                s.last_off = e.off;
                s.st = r.from_st.clone();
            }
            s.channels.insert(format!("{:.1}", r.khz));
            s.snr_db += (r.snr_db - s.snr_db) / s.heard as f32;
        }
        let mut v: Vec<StationRow> = by.into_values().collect();
        v.sort_by(|a, b| b.last.cmp(&a.last).then(a.address.cmp(&b.address)));
        v
    }

    /// The networks of the lists, then the addresses in none (`Unknown`).
    pub fn networks(&self) -> Vec<NetworkRow> {
        let mut v: Vec<NetworkRow> = self
            .lists
            .nets
            .iter()
            .map(|n| {
                let mine = |khz: f64| n.channels.iter().any(|c| (c.khz - khz).abs() < 0.55);
                let heard: Vec<&Entry> = self
                    .entries
                    .iter()
                    .filter(|e| {
                        e.rec.from_st.as_ref().is_some_and(|s| s.net == n.name)
                            || (e.rec.from_st.is_none() && mine(e.rec.khz))
                    })
                    .collect();
                NetworkRow {
                    name: n.name.clone(),
                    what: n.what.clone(),
                    on: !self.off(&n.name),
                    channels: n.channels.len(),
                    in_span: self
                        .channels
                        .values()
                        .filter(|i| i.channel.is_some_and(|c| mine(c.khz)))
                        .count(),
                    heard: heard.len() as u32,
                    last: heard.iter().map(|e| e.rec.utc).max(),
                    date: n.date.clone(),
                }
            })
            .collect();
        let unknown: Vec<&Entry> = self
            .entries
            .iter()
            .filter(|e| !e.rec.from.is_empty() && e.rec.from_st.is_none())
            .collect();
        v.push(NetworkRow {
            name: "Unknown".into(),
            what: "addresses in no list".into(),
            on: true,
            heard: unknown.len() as u32,
            last: unknown.iter().map(|e| e.rec.utc).max(),
            ..NetworkRow::default()
        });
        v
    }

    /// Switch a network on or off (its channels go or come with the next
    /// look at the VFOs). Returns the prefs to keep.
    pub fn toggle_network(&mut self, name: &str) -> AlePrefs {
        let mut p = self.prefs.clone();
        if p.networks_off.iter().any(|n| n == name) {
            p.networks_off.retain(|n| n != name);
        } else {
            p.networks_off.push(name.to_string());
        }
        p
    }

    /// Add an address (and its name) to `own.json`.
    pub fn add_own(&mut self, address: &str, who: &str) -> Result<(), String> {
        lists::add_own_station(
            &self.dir,
            lists::Station {
                address: address.to_ascii_uppercase(),
                who: who.to_string(),
                ..lists::Station::default()
            },
        )?;
        self.reload_lists();
        Ok(())
    }

    /// Add a channel to `own.json`.
    pub fn add_own_channel(&mut self, c: Channel, label: &str) -> Result<(), String> {
        lists::add_own_channel(
            &self.dir,
            lists::Channel {
                khz: c.khz,
                label: label.to_string(),
            },
        )?;
        self.reload_lists();
        Ok(())
    }

    fn reload_lists(&mut self) {
        self.lists = Lists::load(&self.dir);
        self.resolve_all();
        let keys: Vec<_> = self.channels.keys().cloned().collect();
        for k in keys {
            let khz = self.channels[&k].channel.map_or(0.0, |c| c.khz);
            let net = self.network_at(khz);
            if let Some(i) = self.channels.get_mut(&k) {
                i.net = net;
            }
        }
        self.refilter();
    }

    /// The newest date of the downloaded lists (`updated 2026-12-01`).
    pub fn lists_date(&self) -> Option<String> {
        self.lists
            .nets
            .iter()
            .filter(|n| n.name != "Own")
            .map(|n| n.date.clone())
            .filter(|d| !d.is_empty())
            .max()
    }

    /// `[Update]`: fetch the lists on a thread.
    pub fn start_update(&mut self, now: i64) {
        if self.updating.is_some() {
            return;
        }
        let dir = self.dir.clone();
        let date = time::local_date(now, self.offset_at(now));
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("ale-update".into())
            .spawn(move || {
                let _ = tx.send(lists::update(&dir, &date));
            });
        match spawned {
            Ok(_) => {
                self.updating = Some(rx);
                self.notice = Some("updating the lists from the web...".into());
            }
            Err(e) => self.notice = Some(format!("cannot update: {e}")),
        }
    }

    pub fn updating(&self) -> bool {
        self.updating.is_some()
    }

    fn poll_update(&mut self) {
        let Some(rx) = &self.updating else {
            return;
        };
        let Ok(done) = rx.try_recv() else {
            return;
        };
        self.updating = None;
        self.reload_lists();
        self.notice = Some(
            done.iter()
                .map(|u| match &u.result {
                    Ok(n) => format!("{}: {n}", u.source),
                    Err(e) => format!("{}: kept ({e})", u.source),
                })
                .collect::<Vec<_>>()
                .join("; "),
        );
    }

    // ── the detail ─────────────────────────────────────────────────────

    /// The selected call's detail: (label, value) lines, the first the kind.
    pub fn detail_fields(&self) -> Option<Vec<(String, String)>> {
        let e = self.selected_entry()?;
        Some(detail_fields(e, &self.lists))
    }

    pub fn detail_text(&self) -> Option<String> {
        let f = self.detail_fields()?;
        Some(
            f.iter()
                .map(|(l, v)| {
                    if l.is_empty() {
                        format!("          {v}")
                    } else {
                        format!("{l:9}: {v}")
                    }
                })
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }

    /// Where F2 saves the selected call.
    pub fn default_save_path(&self) -> Option<PathBuf> {
        let e = self.selected_entry()?;
        let c = time::civil(e.rec.utc);
        Some(self.dir.join(format!(
            "ale_{:04}{:02}{:02}T{:02}{:02}{:02}Z_{}.txt",
            c.year,
            c.month,
            c.day,
            c.hour,
            c.minute,
            c.second,
            crate::vfo_app::file_safe(if e.rec.from.is_empty() {
                "call"
            } else {
                &e.rec.from
            })
        )))
    }

    pub fn save_selected(&self, path: &Path) -> Result<(), String> {
        let text = self.detail_text().ok_or("no call selected")?;
        std::fs::write(path, text + "\n").map_err(|e| format!("{}: {e}", path.display()))
    }

    // ── Regulars ───────────────────────────────────────────────────────

    pub fn regulars(&self) -> &crate::regulars::RegularsBook {
        &self.regulars
    }

    pub fn regulars_mut(&mut self) -> &mut crate::regulars::RegularsBook {
        &mut self.regulars
    }

    pub fn tick_regulars(&mut self, now: i64) {
        self.regulars.poll();
        self.regulars.set_home(self.location);
        let today = self.date(now);
        self.regulars.keep_fresh(&self.dir, &today, now);
    }

    pub fn next_regulars_period(&mut self, now: i64) {
        let today = self.date(now);
        self.regulars.next_period(&self.dir, &today, now);
    }
}

impl std::fmt::Debug for AleService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AleService")
            .field("dir", &self.dir)
            .field("day", &self.day)
            .field("total", &self.total())
            .finish_non_exhaustive()
    }
}

fn watched(p: &AlePrefs, r: &Record) -> bool {
    p.watched(&r.from) || r.to.iter().any(|t| p.watched(t))
}

fn search_text(r: &Record) -> String {
    let mut s = format!(
        "{} {} {:.1} {}",
        r.kind.name(),
        r.from,
        r.khz,
        r.to.join(" ")
    );
    for a in &r.amd {
        s.push(' ');
        s.push_str(a);
    }
    if let Some(d) = &r.dtm {
        s.push(' ');
        s.push_str(d);
    }
    for st in r.from_st.iter().chain(&r.to_st) {
        s.push_str(&format!(" {} {} {}", st.net, st.who, st.place));
    }
    s
}

/// The km of a station: `8124`, `~1100` approximate, `-` unknown.
pub fn km_text(st: Option<&StationRef>) -> String {
    match st.and_then(|s| s.km.map(|k| (k, s.approx))) {
        Some((k, false)) => format!("{k:.0}"),
        Some((k, true)) => format!("~{k:.0}"),
        None => "-".into(),
    }
}

/// Who a station is in a few words (`HFGCS Lajes, Lajes Field, Azores`).
pub fn who_text(st: Option<&StationRef>) -> String {
    match st {
        Some(s) => [s.who.as_str(), s.place.as_str()]
            .iter()
            .filter(|x| !x.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(", "),
        None => "not in the lists".into(),
    }
}

/// The network of a station for the list: its name, `(?)` in no list.
pub fn net_text(st: Option<&StationRef>) -> String {
    match st {
        Some(s) if !s.net.is_empty() => s.net.clone(),
        Some(_) => "(call sign)".into(),
        None => "(?)".into(),
    }
}

fn kind_long(k: Kind) -> &'static str {
    match k {
        Kind::Sound => "SOUND (a station announcing itself)",
        Kind::Call => "CALL",
        Kind::Amd => "AMD (text message)",
        Kind::Lqa => "LQA (link quality)",
        Kind::Other => "OTHER (caught in the middle)",
    }
}

/// The detail of a call.
pub fn detail_fields(e: &Entry, lists: &Lists) -> Vec<(String, String)> {
    let r = &e.rec;
    let mut f: Vec<(String, String)> = Vec::new();
    let mut put = |l: &str, v: String| f.push((l.to_string(), v));
    put("Kind", kind_long(r.kind).into());
    if !r.from.is_empty() {
        put(
            "From",
            format!(
                "{}{}",
                r.from,
                if r.twas {
                    " (TWAS: no answer wanted)"
                } else {
                    ""
                }
            ),
        );
        put("", who_text(r.from_st.as_ref()));
    }
    for (i, t) in r.to.iter().enumerate() {
        let st = r.to_st.iter().find(|s| s.address == *t);
        put(
            if i == 0 { "To" } else { "" },
            format!("{t}  {}", who_text(st)),
        );
    }
    for a in &r.amd {
        put("Text", a.clone());
    }
    if let Some(d) = &r.dtm {
        put("DTM", d.clone());
    }
    if let Some(q) = &r.lqa {
        let v = |x: Option<u8>, unit: &str| x.map_or("-".to_string(), |x| format!("{x}{unit}"));
        put(
            "LQA",
            format!(
                "SINAD {}, BER {}, multipath {}{}",
                v(q.sinad, " dB"),
                q.ber_rate().map_or("-".into(), |b| format!("{b:.0e}")),
                v(q.mp, " ms"),
                if q.reply { ", reply asked" } else { "" }
            ),
        );
    }
    for (i, c) in r.cmds.iter().enumerate() {
        put(if i == 0 { "Commands" } else { "" }, c.clone());
    }
    for (i, w) in r.words.iter().enumerate() {
        put(if i == 0 { "Words" } else { "" }, w.clone());
    }
    let nets = lists.networks_at(r.khz);
    let sideband = nets.first().map_or("USB", |n| {
        if n.sideband.eq_ignore_ascii_case("lsb") {
            "LSB"
        } else {
            "USB"
        }
    });
    put(
        "Channel",
        format!(
            "{:.1} kHz {sideband}{}",
            r.khz,
            if r.vfo.is_empty() {
                String::new()
            } else {
                format!(" ({})", r.vfo)
            }
        ),
    );
    if let Some(n) = nets.first() {
        put(
            "Network",
            format!("{} ({} channels)", n.name, n.channels.len()),
        );
    }
    put(
        "Signal",
        format!(
            "SNR {:.0} dB, {} words, {} corrected, {} lost",
            r.snr_db, r.received, r.corrected, r.lost
        ),
    );
    let dist = match &r.from_st {
        Some(s) => match (s.km, s.approx, s.net.is_empty()) {
            (Some(k), false, _) => format!("{k:.0} km"),
            (Some(k), true, true) => {
                format!("about {k:.0} km (the call sign's country, {})", s.place)
            }
            (Some(k), true, false) => {
                format!("about {k:.0} km (the network's hub or a grid square)")
            }
            (None, _, _) => "- (no position in the lists, or no location set)".into(),
        },
        None => "-".into(),
    };
    put("Distance", dist);
    put(
        "UTC",
        time::iso_utc(r.utc).replace('T', " ").replace('Z', ""),
    );
    if let Some(s) = &r.from_st
        && !s.net.is_empty()
        && let Some(n) = lists.nets.iter().find(|n| n.name == s.net)
    {
        put("Source", format!("list \"{}\" {}", n.name, n.date));
    }
    if let Some(file) = &r.file {
        put("File", file.clone());
    }
    f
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
    use crate::ale::call::Call;

    pub(crate) const UTC: i64 = 1_796_728_753; // 2026-12-08T11:19:13Z

    fn dir(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("shellsdr-ale-svc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn quiet(_: &str, _: &str, _: bool) {}

    pub(crate) fn svc(d: &Path) -> AleService {
        let mut s = AleService::new(
            d.to_path_buf(),
            TimeZone::UTC,
            AlePrefs::default(),
            Some((54.69, 25.28)),
            UTC,
        );
        s.set_notifier(quiet);
        s
    }

    pub(crate) fn heard(from: &str, to: &[&str], kind: Kind, khz: f64, utc: i64) -> Heard {
        Heard {
            call: RxCall {
                channel: Channel { khz, lsb: false },
                age_s: 0.0,
                call: Call {
                    kind,
                    start: 8000,
                    end: 8000 * 8,
                    from: from.into(),
                    twas: kind == Kind::Sound,
                    to: to.iter().map(|t| t.to_string()).collect(),
                    amd: if kind == Kind::Amd {
                        vec!["QRV 0900".into()]
                    } else {
                        vec![]
                    },
                    dtm: None,
                    lqa: None,
                    cmds: vec![],
                    words: vec![format!("TWAS {from}")],
                    received: 10,
                    corrected: 1,
                    lost: 0,
                    snr_db: 12.0,
                },
            },
            vfo: "Master".into(),
            utc: utc as f64,
            time_source: TimeSource::Wallclock,
            file: None,
        }
    }

    #[test]
    fn calls_go_to_the_day_file_and_into_the_list() {
        let d = dir("calls");
        let mut s = svc(&d);
        s.accept(vec![heard("PLA", &[], Kind::Sound, 11226.0, UTC)], UTC);
        s.accept(
            vec![heard("SL3ZXB", &["LY2BIS"], Kind::Call, 14109.0, UTC + 60)],
            UTC + 60,
        );
        assert_eq!(s.total(), 2);
        let line = std::fs::read_to_string(d.join("2026-12-08.ndjson")).unwrap();
        assert_eq!(line.lines().count(), 2);
        let pla = &s.entries()[0].rec;
        assert_eq!(pla.utc, UTC, "the start of the call");
        assert_eq!(pla.from_st.as_ref().unwrap().net, "HFGCS");
        let e = s.selected_entry().unwrap();
        assert_eq!(e.rec.from, "SL3ZXB", "following: the last call");
        assert_eq!(e.rec.from_st.as_ref().unwrap().place, "Sweden");
        let f = s.detail_fields().unwrap();
        assert_eq!(f[0].1, "CALL");
        assert!(
            f.iter()
                .any(|(l, v)| l == "Distance" && v.contains("Sweden")),
            "{f:?}"
        );
        // the Stations and Networks views
        let st = s.stations();
        assert_eq!(st[0].address, "SL3ZXB");
        assert_eq!(st[1].address, "PLA");
        let nets = s.networks();
        let hfgcs = nets.iter().find(|n| n.name == "HFGCS").unwrap();
        assert_eq!((hfgcs.heard, hfgcs.on), (1, true));
        assert_eq!(nets.last().unwrap().name, "Unknown");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn accepted_calls_are_counted_for_the_report() {
        let d = dir("reported");
        let mut s = svc(&d);
        s.set_prefs(AlePrefs {
            watch: vec!["LY2BIS".into()],
            ..AlePrefs::default()
        });
        s.accept(
            vec![
                heard("PLA", &[], Kind::Sound, 11226.0, UTC),
                heard("PLA", &[], Kind::Sound, 11226.0, UTC + 30),
                heard("SL3ZXB", &["LY2BIS"], Kind::Call, 14109.0, UTC + 60),
                heard("SL3ZXB", &["LY2BIS"], Kind::Amd, 14109.0, UTC + 90),
            ],
            UTC + 90,
        );
        let r = s.take_reported();
        assert_eq!((r.calls, r.soundings, r.amd, r.lqa), (4, 2, 1, 0));
        assert_eq!(r.stations, ["PLA".to_string(), "SL3ZXB".to_string()].into());
        assert_eq!(
            r.channels,
            ["11226.0".to_string(), "14109.0".to_string()].into()
        );
        // a watched address twice, the AMD text once
        let watch = r
            .events
            .iter()
            .filter(|(t, _)| t.starts_with("WATCH "))
            .count();
        assert_eq!(watch, 2);
        let amd: Vec<_> = r
            .events
            .iter()
            .filter(|(t, _)| t.starts_with("AMD "))
            .collect();
        assert_eq!(amd.len(), 1);
        assert_eq!(
            amd[0],
            &(
                "AMD from SL3ZXB to LY2BIS on 14109.0 kHz: QRV 0900".to_string(),
                14_109_000
            )
        );
        assert_eq!(s.take_reported(), Reported::default(), "taken once");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn another_programs_lines_and_midnight_are_followed() {
        let d = dir("follow");
        let mut s = svc(&d);
        // DSQrust appends a call
        let mut r = Record::from_call(
            &heard("ADW", &[], Kind::Sound, 11226.0, 0).call.call,
            UTC as f64 - 1.0,
            8000.0,
            11226.0,
            "",
            "DSQrust",
        );
        r.utc = UTC + 5;
        append_line(&d.join("2026-12-08.ndjson"), &r.to_line()).unwrap();
        append_line(
            &d.join("2026-12-08.ndjson"),
            r#"{"v":1,"mode":"rtty","utc":"2026-12-08T11:00:00Z"}"#,
        )
        .unwrap();
        s.tick(UTC + 10);
        assert_eq!(s.total(), 1);
        assert_eq!(
            s.entries()[0].rec.from_st.as_ref().unwrap().who,
            "HFGCS Andrews",
            "resolved when read"
        );
        // midnight: the new day's (empty) list
        // live, the app moves the clock with the wall clock
        s.set_clock((UTC + 13 * 3600) as f64);
        s.tick(UTC + 13 * 3600);
        assert_eq!(s.day(), "2026-12-09");
        assert_eq!(s.total(), 0);
        s.show_day(Some("2026-12-08"), UTC + 13 * 3600);
        assert_eq!((s.total(), s.is_today()), (1, false));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn filters_and_soundings() {
        let d = dir("filters");
        let mut s = svc(&d);
        s.accept(
            vec![
                heard("PLA", &[], Kind::Sound, 11226.0, UTC),
                heard("ICRC12", &["ICRC01"], Kind::Amd, 9106.0, UTC + 1),
                heard("JNR", &["AED"], Kind::Call, 10194.0, UTC + 2),
            ],
            UTC,
        );
        assert_eq!(s.len(), 3);
        let mut p = s.prefs().clone();
        p.soundings = false;
        s.set_prefs(p);
        assert_eq!(s.len(), 2, "soundings hidden, still kept");
        assert_eq!(s.counts(), (3, 1, 1));
        s.set_amd_only(true);
        assert_eq!(s.len(), 1);
        s.clear_filters();
        s.set_query("aed");
        assert_eq!(s.row(0).unwrap().rec.from, "JNR");
        s.clear_filters();
        s.next_kind_filter();
        assert_eq!(
            s.len(),
            1,
            "the sounding filter shows them even when hidden"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_watched_address_rings_once() {
        let d = dir("watch");
        let mut s = svc(&d);
        let mut p = s.prefs().clone();
        p.watch = vec!["jnr".into()];
        s.set_prefs(p);
        s.accept(vec![heard("PLA", &[], Kind::Sound, 11226.0, UTC)], UTC);
        assert!(s.alert().is_none());
        s.accept(
            vec![heard("ADW", &["JNR"], Kind::Call, 11226.0, UTC + 3)],
            UTC,
        );
        let a = s.alert().unwrap();
        assert!(
            a.summary.contains("JNR heard on 11226.0 kHz"),
            "{}",
            a.summary
        );
        assert!(s.take_bell() && !s.take_bell());
        assert!(s.selected_entry().unwrap().watched);
        s.set_watched_only(true);
        assert_eq!(s.len(), 1);
        s.acknowledge_alert();
        assert!(s.alert().is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn channels_networks_and_own_stations() {
        let d = dir("nets");
        let mut s = svc(&d);
        let wanted = s.wanted_channels();
        assert!(wanted.iter().any(|c| c.khz == 11226.0) && wanted.iter().any(|c| c.khz == 14109.0));
        let p = s.toggle_network("HFGCS");
        s.set_prefs(p);
        assert!(!s.wanted_channels().iter().any(|c| c.khz == 11226.0));
        assert!(!s.networks().iter().find(|n| n.name == "HFGCS").unwrap().on);
        let ch = Channel {
            khz: 14109.0,
            lsb: false,
        };
        s.set_channels(&[("Master".into(), ch)]);
        assert_eq!(s.channels().next().unwrap().net, "HFLink");
        s.set_status(
            "Master",
            vec![ChannelStatus {
                channel: ch,
                busy: Some(Kind::Sound),
                level_db: -50.0,
            }],
        );
        assert_eq!(s.channels().next().unwrap().busy, Some(Kind::Sound));
        s.accept(vec![heard("XSS", &[], Kind::Sound, 14109.0, UTC)], UTC);
        assert_eq!(s.channels().next().unwrap().calls, 1);
        assert!(s.entries()[0].rec.from_st.is_none());
        s.add_own("xss", "my friend").unwrap();
        assert_eq!(
            s.entries()[0].rec.from_st.as_ref().unwrap().who,
            "my friend"
        );
        s.add_own_channel(
            Channel {
                khz: 7000.0,
                lsb: false,
            },
            "mine",
        )
        .unwrap();
        assert_eq!(s.network_at(7000.0), "(own)");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn prefs_round_trip_through_the_settings() {
        let p = AlePrefs {
            networks_off: vec!["MARS".into(), "US DEA".into()],
            watch: vec!["JNR".into()],
            soundings: false,
            alert_sound: false,
            notifications: true,
        };
        let mut s = Settings::new();
        p.write_to(&mut s);
        assert_eq!(AlePrefs::from_settings(&s), p);
        assert_eq!(
            AlePrefs::from_settings(&Settings::new()),
            AlePrefs::default()
        );
    }
}
