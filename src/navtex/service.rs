//! The NAVTEX message service (spec 34.4): the framer of the VFO's text,
//! the records of the day in view, the day files, repeats, filters, the
//! search and rescue alert and the detail. The UI (`navtex_app`,
//! `ui::navtex_view`) drives it; the text comes from the NAVTEX VFO's
//! processor.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, unbounded};
use serde_json::Value;

use super::frame::{Frame, Framer, Kind};
use super::held::Held;
use super::identify::{Evidence, Recent};
use super::record::{self, Record, StationRef};
use super::stations::{How, Query, Stations};
use crate::dsc::record::TimeSource;
use crate::dsc::time::{self, TimeZone};

/// The project name in saved file names.
pub const PROJECT: &str = "shellsdr-navtex";

type Settings = serde_json::Map<String, Value>;

/// The menus' settings, kept in the VFO's `NAVTEX` table next to the
/// schema's fields.
#[derive(Debug, Clone, PartialEq)]
pub struct NavtexPrefs {
    /// Only the subjects a ship cannot refuse (A, B, D, L).
    pub safety_only: bool,
    /// Only search and rescue (D).
    pub sar_only: bool,
    /// Hide free text.
    pub hide_text: bool,
    /// Every copy of a repeated message.
    pub every_copy: bool,
    pub alert_sound: bool,
    pub notifications: bool,
}

impl Default for NavtexPrefs {
    fn default() -> Self {
        Self {
            safety_only: false,
            sar_only: false,
            hide_text: false,
            every_copy: false,
            alert_sound: true,
            notifications: true,
        }
    }
}

const KEYS: [&str; 6] = [
    "filter_safety",
    "filter_sar",
    "hide_text",
    "every_copy",
    "alert_sound",
    "notifications",
];

impl NavtexPrefs {
    pub fn from_settings(s: &Settings) -> Self {
        let d = Self::default();
        let b = |k: &str, dflt: bool| s.get(k).and_then(Value::as_bool).unwrap_or(dflt);
        Self {
            safety_only: b(KEYS[0], d.safety_only),
            sar_only: b(KEYS[1], d.sar_only),
            hide_text: b(KEYS[2], d.hide_text),
            every_copy: b(KEYS[3], d.every_copy),
            alert_sound: b(KEYS[4], d.alert_sound),
            notifications: b(KEYS[5], d.notifications),
        }
    }

    pub fn write_to(&self, s: &mut Settings) {
        for (k, v) in KEYS.iter().zip([
            self.safety_only,
            self.sar_only,
            self.hide_text,
            self.every_copy,
            self.alert_sound,
            self.notifications,
        ]) {
            s.insert((*k).into(), v.into());
        }
    }
}

/// Where the characters came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Origin {
    /// The VFO frequency (kHz).
    pub khz: f64,
    /// `NAVTEX 518.0 kHz`.
    pub src: String,
    /// The recording played, and how its time was found.
    pub file: Option<(String, TimeSource)>,
}

/// A record in view.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub seq: u64,
    pub rec: Record,
}

/// An alert being shown.
#[derive(Debug, Clone, PartialEq)]
pub struct AlertInfo {
    pub summary: String,
    pub seq: u64,
}

/// What the UI should do once (the bell).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Effects {
    pub bell: bool,
}

/// What the Report takes (spec 34.7): accepted since it last took them,
/// whatever the day in view.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Reported {
    /// New messages (a repeat counts once, serial 00 every time), of them
    /// safety (A, B, D, L) and search and rescue (D).
    pub messages: u64,
    pub safety: u64,
    pub sar: u64,
    /// Free texts (`DE <call>` broadcasts).
    pub texts: u64,
    /// Messages received again.
    pub repeats: u64,
    /// Search and rescue messages: a line for the log each, and the
    /// frequency of the VFO it came from (Hz).
    pub alerts: Vec<(String, u64)>,
    /// Stations heard: their name, else the call of a free text.
    pub stations: BTreeSet<String>,
}

enum WriteJob {
    Line(PathBuf, String),
    Barrier(Sender<()>),
}

fn desktop_notify(summary: &str, body: &str, critical: bool) {
    let _ = crate::dsc::notify::desktop(summary, body, critical);
}

fn append_line(path: &Path, line: &str) -> Result<(), String> {
    if let Some(d) = path.parent() {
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

/// The service.
pub struct NavtexService {
    /// The Regulars view's counts (SPECIFICATION.md 61).
    regulars: crate::regulars::RegularsBook,
    dir: PathBuf,
    tz: TimeZone,
    prefs: NavtexPrefs,
    location: Option<(f64, f64)>,
    stations: Stations,
    /// The stations found for a letter earlier the same day (0.4.44).
    recent: Recent,
    /// A framer per VFO (1.0.0: two NAVTEX VFOs never mix characters),
    /// with where its characters come from; by VFO name.
    sources: Vec<(String, Framer, Origin)>,
    /// With several VFOs: their characters together, each run marked with
    /// the VFO it came from; and the VFO of the last run.
    live: String,
    live_from: String,
    entries: Vec<Entry>,
    /// Indices of `entries` in view after the filters and repeats.
    rows: Vec<usize>,
    /// Receptions of each repeat key, by entry index.
    copies: HashMap<(u64, String), Vec<usize>>,
    selected: Option<usize>,
    follow: bool,
    query: String,
    /// The reception clock (UTC s): the recording's time during playback.
    clock: f64,
    sync: bool,
    afc_hz: f32,
    /// Each VFO's decoder state (in phase, AFC), by VFO name (0.5.14).
    status: HashMap<String, (bool, f32)>,
    alert: Option<AlertInfo>,
    effects: Effects,
    notifier: fn(&str, &str, bool),
    /// The local date in view, and whether it is today's (followed).
    day: String,
    today: bool,
    offset: u64,
    own_lines: HashMap<String, usize>,
    /// Repeat keys received in this session (the Report's repeats when
    /// another day is in view).
    heard: HashSet<(u64, String)>,
    reported: Reported,
    next_seq: u64,
    writer: Sender<WriteJob>,
    write_errors: Receiver<String>,
    notices: VecDeque<String>,
    /// What the VFOs have open, kept against a crash (0.6.38-b).
    held: Held,
}

/// The file of what the VFOs have open, in the message folder: the
/// program's own (DSQrust's is `.dsqrust_navtex_open`), as both may write
/// to one folder.
pub const HELD_FILE: &str = ".shellsdr_navtex_open";

impl NavtexService {
    /// The service for `dir`, viewing the local day of `now`.
    pub fn new(
        dir: PathBuf,
        tz: TimeZone,
        prefs: NavtexPrefs,
        location: Option<(f64, f64)>,
        now: i64,
    ) -> Self {
        let (writer, jobs) = unbounded::<WriteJob>();
        let (err_tx, write_errors) = unbounded::<String>();
        let _ = std::thread::Builder::new()
            .name("navtex-writer".into())
            .spawn(move || {
                for job in jobs {
                    match job {
                        WriteJob::Line(path, line) => {
                            if let Err(e) = append_line(&path, &line) {
                                let _ = err_tx.send(format!("cannot write the message: {e}"));
                            }
                        }
                        WriteJob::Barrier(done) => {
                            let _ = done.send(());
                        }
                    }
                }
            });
        let (stations, notes) = Stations::load(&dir);
        let mut s = Self {
            regulars: {
                let mut b =
                    crate::regulars::RegularsBook::new("navtex", super::regulars::sightings);
                b.utc_hours = true;
                b
            },
            held: Held::new(&dir, HELD_FILE),
            dir,
            tz,
            prefs,
            location,
            stations,
            recent: Recent::default(),
            sources: Vec::new(),
            live: String::new(),
            live_from: String::new(),
            entries: Vec::new(),
            rows: Vec::new(),
            copies: HashMap::new(),
            selected: None,
            follow: true,
            query: String::new(),
            clock: 0.0,
            sync: false,
            afc_hz: 0.0,
            status: HashMap::new(),
            alert: None,
            effects: Effects::default(),
            notifier: desktop_notify,
            day: String::new(),
            today: true,
            offset: 0,
            own_lines: HashMap::new(),
            heard: HashSet::new(),
            reported: Reported::default(),
            next_seq: 1,
            writer,
            write_errors,
            notices: VecDeque::new(),
        };
        for n in notes {
            s.notice(n);
        }
        s.open_day(&s.local_date(now), true);
        s.take_left();
        s
    }

    pub fn set_notifier(&mut self, f: fn(&str, &str, bool)) {
        self.notifier = f;
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn prefs(&self) -> &NavtexPrefs {
        &self.prefs
    }

    pub fn location(&self) -> Option<(f64, f64)> {
        self.location
    }

    pub fn stations(&self) -> &Stations {
        &self.stations
    }

    pub fn set_prefs(&mut self, prefs: NavtexPrefs) {
        self.prefs = prefs;
        self.refilter_keep_selection();
    }

    pub fn set_location(&mut self, loc: Option<(f64, f64)>) {
        self.location = loc;
    }

    /// Another message folder: the stations and the view reload.
    pub fn set_dir(&mut self, dir: PathBuf, now: i64) {
        if dir == self.dir {
            return;
        }
        self.flush();
        self.held = Held::new(&dir, HELD_FILE);
        self.dir = dir;
        self.regulars.reset();
        let (st, notes) = Stations::load(&self.dir);
        self.stations = st;
        for n in notes {
            self.notice(n);
        }
        self.own_lines.clear();
        let d = self.local_date(now);
        self.open_day(&d, true);
        self.take_left();
    }

    /// What the receivers have open now (0.6.38-b): kept in [`HELD_FILE`]
    /// every few seconds while it changes, against a crash or a kill.
    pub fn hold(&mut self, open: Vec<(Frame, Origin)>) {
        // a recording can be played again: only what is on the air
        let lines = open
            .iter()
            .filter(|(_, o)| o.file.is_none())
            .map(|(f, o)| {
                let mut r = Record::from_frame(f, o.khz, &o.src, TimeSource::Wallclock);
                r.rx = self.location;
                r.to_line()
            })
            .collect();
        self.held.set(lines);
    }

    /// What a program that ended without closing it left open: taken in as
    /// received then, unless a day in view has it already.
    fn take_left(&mut self) {
        for line in self.held.take_left() {
            let Some(mut r) = Record::from_line(&line) else {
                continue;
            };
            let have = self.entries.iter().any(|e| {
                e.rec.utc == r.utc && e.rec.khz == r.khz && e.rec.kind == r.kind && e.rec.id == r.id
            });
            if have {
                continue;
            }
            let utc = r.utc as f64;
            self.assign(&mut r, utc);
            let _ = self.write(r);
        }
    }

    /// Save the live text (0.6.38-b): what every VFO has open, a message
    /// without its `NNNN` or a free text, goes to the list and the day
    /// file, as `NNNN` would close it; the live text starts again and
    /// reception goes on. How many VFOs had something.
    /// With nothing open, the live text not yet in the list is saved as a
    /// free text; the live text is left as it is when there was nothing to
    /// save (0.6.40-b: it was cleared, and a message that had timed out
    /// seemed lost).
    pub fn save_live(&mut self) -> usize {
        let before = self.reported_total();
        let cut: Vec<Vec<Frame>> = self.sources.iter_mut().map(|(_, f, _)| f.cut()).collect();
        if cut.iter().any(|c| !c.is_empty()) {
            self.live.clear();
            self.live_from.clear();
        }
        for (i, frames) in cut.into_iter().enumerate() {
            self.accept_from(i, frames);
        }
        self.reported_total() - before
    }

    fn reported_total(&self) -> usize {
        (self.reported.messages + self.reported.repeats + self.reported.texts) as usize
    }

    /// Reception stopped (0.6.38-b): what every VFO has open is closed as
    /// it is.
    pub fn close_open(&mut self) {
        self.close_each(Framer::flush);
    }

    /// The NAVTEX VFOs on now, with their frequency (kHz): what a VFO that
    /// went off or was turned away from its frequency had open is closed
    /// (0.6.38-b).
    pub fn keep_vfos(&mut self, on: &[(String, f64)]) {
        let mut i = 0;
        while i < self.sources.len() {
            let (name, _, o) = &self.sources[i];
            let now = on.iter().find(|(n, _)| n == name).map(|(_, k)| *k);
            if now.is_some_and(|k| (k - o.khz).abs() < 1e-6) {
                i += 1;
                continue;
            }
            let closed = self.sources[i].1.flush();
            self.accept_from(i, closed);
            if now.is_none() {
                self.sources.remove(i);
            } else {
                i += 1;
            }
        }
    }

    fn local_date(&self, utc: i64) -> String {
        time::local_date(utc, time::offset_at(&self.tz, utc))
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
    pub fn tick_regulars(&mut self, now: i64) {
        self.regulars.poll();
        self.regulars.set_home(self.location);
        let today = self.local_date(now);
        self.regulars.keep_fresh(&self.dir, &today, now);
    }

    pub fn next_regulars_period(&mut self, now: i64) {
        let today = self.local_date(now);
        self.regulars.next_period(&self.dir, &today, now);
    }

    /// The time zone the days are local to.
    pub fn tz(&self) -> &TimeZone {
        &self.tz
    }

    /// The local date in view (`YYYY-MM-DD`), and whether it is today.
    pub fn day(&self) -> (&str, bool) {
        (&self.day, self.today)
    }

    pub fn day_file(&self) -> PathBuf {
        self.dir.join(format!("{}.ndjson", self.day))
    }

    fn open_day(&mut self, day: &str, today: bool) {
        // the file is read from its start: lines this service wrote are
        // read back as any other (the writer has them all in the file)
        self.flush_writer();
        self.own_lines.clear();
        self.day = day.to_string();
        self.today = today;
        self.offset = 0;
        self.entries.clear();
        self.copies.clear();
        // what the day's records tell is learnt again as they are read
        self.recent.clear();
        self.rows.clear();
        self.selected = None;
        self.follow_file();
        self.refilter();
    }

    /// Show the day `days` before (negative) or after today's in view;
    /// back on today's it is followed again.
    pub fn step_day(&mut self, days: i64, now: i64) {
        let Some(cur) = time::parse_iso_utc(&format!("{}T12:00:00Z", self.day)) else {
            return;
        };
        let want = time::local_date(cur + days * 86_400, 0);
        let today = self.local_date(now);
        if want > today {
            return;
        }
        let is_today = want == today;
        self.open_day(&want, is_today);
    }

    /// Show the local date `date` (`YYYY-MM-DD`, not after today's).
    pub fn view_day(&mut self, date: &str, now: i64) -> Result<(), String> {
        let date = date.trim();
        if date.len() != 10 || time::parse_iso_utc(&format!("{date}T12:00:00Z")).is_none() {
            return Err(format!("{date}: not a date (YYYY-MM-DD)"));
        }
        let today = self.local_date(now);
        if date > today.as_str() {
            return Err(format!("{date} is after today"));
        }
        self.open_day(date, date == today);
        Ok(())
    }

    /// The dates with a day file in the message directory, oldest first.
    pub fn day_dates(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_str()?.strip_suffix(".ndjson")?.to_string();
                (n.len() == 10 && time::parse_iso_utc(&format!("{n}T12:00:00Z")).is_some())
                    .then_some(n)
            })
            .collect();
        v.sort();
        v
    }

    /// The periodic work (about once a second, `now` the wall clock):
    /// midnight, the day file grown by others, the framer's gaps, writer
    /// errors.
    pub fn tick(&mut self, now: i64) {
        if self.today && self.local_date(now) != self.day {
            self.flush_writer();
            self.own_lines.clear();
            let d = self.local_date(now);
            self.open_day(&d, true);
        } else if self.today {
            let before = self.entries.len();
            self.follow_file();
            if self.entries.len() != before {
                self.refilter_keep_selection();
            }
        }
        let t = if self.clock > 0.0 {
            self.clock
        } else {
            now as f64
        };
        self.close_each(|f| f.tick(t));
        while let Ok(e) = self.write_errors.try_recv() {
            self.notice(e);
        }
        let open = self
            .sources
            .iter()
            .filter_map(|(_, f, o)| Some((f.peek()?, o.clone())))
            .collect();
        self.hold(open);
        if let Err(e) = self.held.tick(now) {
            self.notice(format!("cannot keep the live text: {e}"));
        }
    }

    /// Read the whole lines appended to the day file since the last read.
    fn follow_file(&mut self) {
        let path = self.day_file();
        let Ok(mut f) = std::fs::File::open(&path) else {
            return;
        };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.offset {
            self.offset = 0;
            self.entries.clear();
            self.copies.clear();
            self.recent.clear();
        }
        if len == self.offset || f.seek(SeekFrom::Start(self.offset)).is_err() {
            return;
        }
        let mut bytes = Vec::new();
        if f.read_to_end(&mut bytes).is_err() {
            return;
        }
        let Some(end) = bytes.iter().rposition(|&b| b == b'\n') else {
            return;
        };
        self.offset += end as u64 + 1;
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
            if let Some(mut r) = Record::from_line(line) {
                let utc = r.utc as f64;
                self.assign(&mut r, utc);
                self.add(r);
            }
        }
    }

    fn add(&mut self, rec: Record) -> usize {
        let i = self.entries.len();
        if let Some(k) = rec.repeat_key() {
            self.copies.entry(k).or_default().push(i);
        }
        self.entries.push(Entry {
            seq: self.next_seq,
            rec,
        });
        self.next_seq += 1;
        i
    }

    /// The decoder's state (in phase, AFC offset).
    pub fn set_status(&mut self, sync: bool, afc_hz: f32) {
        self.sync = sync;
        self.afc_hz = afc_hz;
    }

    /// VFO `vfo`'s decoder state (and the last one's for the view).
    pub fn set_status_of(&mut self, vfo: &str, sync: bool, afc_hz: f32) {
        self.set_status(sync, afc_hz);
        self.status.insert(vfo.to_string(), (sync, afc_hz));
    }

    /// VFO `vfo`'s state: in phase, AFC (not in phase before it decodes).
    pub fn status_of(&self, vfo: &str) -> (bool, f32) {
        self.status.get(vfo).copied().unwrap_or((false, 0.0))
    }

    /// VFO `vfo`'s last characters, as they came (empty before any).
    pub fn live_of(&self, vfo: &str) -> &str {
        self.sources
            .iter()
            .find(|(n, _, _)| n == vfo)
            .map_or("", |(_, f, _)| f.live())
    }

    /// The message VFO `vfo` is receiving: (id, body so far).
    pub fn receiving_of(&self, vfo: &str) -> Option<(&str, &str)> {
        self.sources
            .iter()
            .find(|(n, _, _)| n == vfo)
            .and_then(|(_, f, _)| f.receiving())
    }

    /// How many VFOs have sent text.
    pub fn source_count(&self) -> usize {
        self.sources.len()
    }

    pub fn sync(&self) -> bool {
        self.sync
    }

    pub fn afc_hz(&self) -> f32 {
        self.afc_hz
    }

    pub fn set_clock(&mut self, t: f64) {
        self.clock = t;
    }

    /// Characters from the VFO that came at `t` (UTC s).
    pub fn receive(&mut self, text: &str, t: f64, origin: Origin) {
        self.receive_from("", text, t, origin);
    }

    /// Characters from the VFO named `vfo` that came at `t` (UTC s); each
    /// VFO has its own framer (1.0.0).
    pub fn receive_from(&mut self, vfo: &str, text: &str, t: f64, origin: Origin) {
        let i = match self.sources.iter().position(|(n, _, _)| n == vfo) {
            Some(i) => i,
            None => {
                self.sources
                    .push((vfo.to_string(), Framer::default(), origin.clone()));
                self.sources.len() - 1
            }
        };
        if self.sources[i].2.khz != origin.khz {
            // the VFO moved: what was open belongs to the old frequency
            let closed = self.sources[i].1.flush();
            self.accept_from(i, closed);
        }
        self.sources[i].2 = origin.clone();
        self.clock = self.clock.max(t);
        if !text.is_empty() {
            self.live_push(vfo, &origin, text);
        }
        let closed = self.sources[i].1.push(text, t);
        self.accept_from(i, closed);
    }

    /// A line of its own in the combined live text (what became of what
    /// came before it); the VFO's next text starts with its mark again.
    fn live_mark(&mut self, vfo: &str, o: &Origin, note: &str) {
        let name = if vfo.is_empty() { o.src.as_str() } else { vfo };
        if !self.live.is_empty() && !self.live.ends_with('\n') {
            self.live.push('\n');
        }
        self.live
            .push_str(&format!("[{name} {:.1}] {note}\n", o.khz));
        self.live_from.clear();
    }

    /// The combined live text, a VFO's run starting with its mark.
    fn live_push(&mut self, vfo: &str, o: &Origin, text: &str) {
        if self.live_from != vfo {
            if !self.live.is_empty() && !self.live.ends_with('\n') {
                self.live.push('\n');
            }
            let name = if vfo.is_empty() { o.src.as_str() } else { vfo };
            self.live.push_str(&format!("[{name} {:.1}] ", o.khz));
            self.live_from = vfo.to_string();
        }
        self.live.extend(text.chars().filter_map(|c| match c {
            '\r' => None,
            '\u{7}' => Some('\''),
            c => Some(c),
        }));
        if self.live.len() > crate::navtex::frame::LIVE_MAX {
            let cut = self.live.len() - crate::navtex::frame::LIVE_MAX;
            let cut = (cut..self.live.len())
                .find(|&i| self.live.is_char_boundary(i))
                .unwrap_or(self.live.len());
            self.live.drain(..cut);
        }
    }

    /// Close what each framer gives back from `f`, with its origin.
    fn close_each(&mut self, mut f: impl FnMut(&mut Framer) -> Vec<Frame>) {
        for i in 0..self.sources.len() {
            let closed = f(&mut self.sources[i].1);
            self.accept_from(i, closed);
        }
    }

    /// Frames closed by source `i`'s framer: to the list, and a line in
    /// the live text saying where each went (0.6.40-b).
    fn accept_from(&mut self, i: usize, frames: Vec<Frame>) {
        if frames.is_empty() {
            return;
        }
        let o = self.sources[i].2.clone();
        let vfo = self.sources[i].0.clone();
        for note in self.accept_frames(frames, &o) {
            self.sources[i].1.mark(&note);
            self.live_mark(&vfo, &o, &note);
        }
    }

    /// The last characters received: one VFO's as they came, several
    /// VFOs' each run marked with its VFO.
    pub fn live(&self) -> &str {
        match self.sources.as_slice() {
            [] => "",
            [(_, f, _)] => f.live(),
            _ => &self.live,
        }
    }

    /// The message being received: (id, body so far), the first VFO's
    /// that has one open.
    pub fn receiving(&self) -> Option<(&str, &str)> {
        self.sources.iter().find_map(|(_, f, _)| f.receiving())
    }

    /// Frames closed by a framer of the caller's (one per source, when
    /// several decode at once; DSQrust), from `o`. What became of each, a
    /// line for the live text.
    pub fn accept_frames(&mut self, frames: Vec<Frame>, o: &Origin) -> Vec<String> {
        let mut notes = Vec::new();
        for f in frames {
            let ts = o.file.as_ref().map_or(TimeSource::Wallclock, |(_, t)| *t);
            let mut r = Record::from_frame(&f, o.khz, &o.src, ts);
            r.file = o.file.as_ref().map(|(n, _)| n.clone());
            r.rx = self.location;
            self.assign(&mut r, f.start);
            notes.push(self.write(r));
        }
        notes
    }

    /// A record's station and what its text is about (spec 52): a
    /// message's by [`Stations::identify`], with what was found earlier the
    /// same day; a free text's by the call after `DE`. A station found
    /// surely is remembered for its letter. Records read from the day
    /// files are found again, so an older line gets the table of today.
    fn assign(&mut self, r: &mut Record, utc: f64) {
        let loc = r.rx.or(self.location);
        match r.kind {
            Kind::Message => {
                let v = self.stations.identify(
                    &Query {
                        khz: r.khz,
                        b1: r.b1,
                        utc,
                        text: &r.text,
                        loc,
                    },
                    &self.recent,
                );
                r.about = v.about.clone();
                r.st = v.station.map(|s| {
                    let mut x = StationRef::new(s, v.how, loc);
                    x.why = v.why.clone();
                    x
                });
                let keep = match (v.sure, v.station, v.letter) {
                    (true, Some(s), Some(l)) => Some((s.name.clone(), l)),
                    _ => None,
                };
                if let Some((name, l)) = keep {
                    self.recent.put(r.khz, Some(l), &name, utc);
                }
            }
            Kind::Text => {
                r.about = Evidence::read(&r.text).about();
                r.st =
                    r.de.as_deref()
                        .and_then(|c| self.stations.for_call(c))
                        .map(|s| StationRef::new(s, How::Call, loc));
            }
        }
    }

    /// To the day file and, today, the list; what became of it, for the
    /// live text.
    fn write(&mut self, r: Record) -> String {
        let line = r.to_line();
        let date = self.local_date(r.utc);
        let path = self.dir.join(format!("{date}.ndjson"));
        let _ = self.writer.send(WriteJob::Line(path, line.clone()));
        let key = r.repeat_key();
        let new_key = key.as_ref().is_none_or(|k| {
            !self.heard.contains(k) && !(date == self.day && self.copies.contains_key(k))
        });
        if let Some(k) = key {
            self.heard.insert(k);
        }
        let sar = r.kind == Kind::Message && record::is_sar(r.b2) && new_key;
        let summary = format!(
            "NAVTEX {} {}: {}",
            r.id,
            r.st.as_ref().map_or("", |s| s.name.as_str()),
            first_line(&r.text)
        );
        self.count_reported(&r, new_key, &summary);
        if date != self.day {
            return format!("-- in the day file {date} --");
        }
        *self.own_lines.entry(line).or_insert(0) += 1;
        let i = self.add(r);
        let note = self.note_of(i);
        if sar {
            self.alert = Some(AlertInfo {
                summary: summary.clone(),
                seq: self.entries[i].seq,
            });
            if self.prefs.alert_sound {
                self.effects.bell = true;
            }
            if self.prefs.notifications {
                (self.notifier)("NAVTEX search and rescue", &summary, true);
            }
        }
        self.refilter_keep_selection();
        note
    }

    /// Where entry `i` went, for the live text: `-- in the list: EA66,
    /// copy 3 (Every copy lists each) --`.
    fn note_of(&self, i: usize) -> String {
        let r = &self.entries[i].rec;
        let what = match r.kind {
            Kind::Text => "free text".to_string(),
            Kind::Message if r.id.is_empty() => "a message".to_string(),
            Kind::Message => r.id.clone(),
        };
        let mut s = format!("-- in the list: {what}");
        if r.kind == Kind::Message && !r.complete {
            s += ", incomplete";
        }
        let n = self.received_times(i);
        if n > 1 {
            s += &format!(", copy {n}");
            if !self.prefs.every_copy {
                s += " (listed once; Every copy lists each)";
            }
        }
        if !self.passes(r) {
            s += " (a filter hides it)";
        }
        s + " --"
    }

    /// Count a received record for the Report.
    fn count_reported(&mut self, r: &Record, new_key: bool, summary: &str) {
        let rep = &mut self.reported;
        let station =
            r.st.as_ref()
                .map(|s| s.name.clone())
                .or_else(|| r.de.clone())
                .filter(|s| !s.is_empty());
        if let Some(st) = station {
            rep.stations.insert(st);
        }
        match r.kind {
            Kind::Text => rep.texts += 1,
            Kind::Message if !new_key => rep.repeats += 1,
            Kind::Message => {
                rep.messages += 1;
                if record::is_safety(r.b2) {
                    rep.safety += 1;
                }
                if record::is_sar(r.b2) {
                    rep.sar += 1;
                    rep.alerts.push((
                        format!("SEARCH AND RESCUE {}", &summary[7..]),
                        (r.khz * 1000.0).round() as u64,
                    ));
                }
            }
        }
    }

    /// What was accepted since the Report last asked.
    pub fn take_reported(&mut self) -> Reported {
        std::mem::take(&mut self.reported)
    }

    /// Close what is open and wait for the writer (quitting, another folder).
    pub fn flush(&mut self) {
        self.close_each(Framer::flush);
        self.flush_writer();
        // everything open is in the day files now
        let _ = self.held.clear();
    }

    fn flush_writer(&mut self) {
        let (tx, rx) = crossbeam_channel::bounded(1);
        if self.writer.send(WriteJob::Barrier(tx)).is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(10));
        }
    }

    // ── the list ─────────────────────────────────────────────────────────

    /// The index of the copy shown for entry `i` (the best of its repeats:
    /// a complete one, then the fewest unreadable characters, then the
    /// latest).
    fn shown_copy(&self, i: usize) -> usize {
        let Some(k) = self.entries[i].rec.repeat_key() else {
            return i;
        };
        let Some(all) = self.copies.get(&k) else {
            return i;
        };
        *all.iter()
            .max_by_key(|&&j| {
                let r = &self.entries[j].rec;
                (r.complete, std::cmp::Reverse(r.lost()), j)
            })
            .unwrap_or(&i)
    }

    /// How many times the message of entry `i` was received.
    pub fn received_times(&self, i: usize) -> usize {
        self.entries[i]
            .rec
            .repeat_key()
            .and_then(|k| self.copies.get(&k))
            .map_or(1, Vec::len)
    }

    fn passes(&self, r: &Record) -> bool {
        let p = &self.prefs;
        let msg = r.kind == Kind::Message;
        (!p.hide_text || msg)
            && (!p.safety_only || (msg && record::is_safety(r.b2)))
            && (!p.sar_only || (msg && record::is_sar(r.b2)))
            && matches(&self.query, r)
    }

    /// The entries listed, in order: one copy per repeat unless every
    /// copy is listed; those passing the filters, or all of them.
    fn listed(&self, filtered: bool) -> Vec<usize> {
        let mut rows = Vec::new();
        for i in 0..self.entries.len() {
            let shown = if self.prefs.every_copy {
                i
            } else {
                // a repeat key is listed once, where it was first heard
                let r = &self.entries[i].rec;
                match r.repeat_key().and_then(|k| self.copies.get(&k)) {
                    Some(all) if all[0] != i => continue,
                    _ => self.shown_copy(i),
                }
            };
            if !filtered || self.passes(&self.entries[shown].rec) {
                rows.push(shown);
            }
        }
        rows
    }

    fn refilter(&mut self) {
        self.rows = self.listed(true);
        self.selected = if self.follow {
            self.rows.len().checked_sub(1)
        } else {
            self.selected
                .map(|s| s.min(self.rows.len().saturating_sub(1)))
                .filter(|_| !self.rows.is_empty())
        };
    }

    /// What a selection holds on to: the message (any of its copies), or
    /// the reception without a repeat key.
    fn selection_key(&self, i: usize) -> (u64, String) {
        let e = &self.entries[i];
        e.rec
            .repeat_key()
            .unwrap_or_else(|| (u64::MAX, e.seq.to_string()))
    }

    /// Re-applies the filters keeping the selection on its message; a
    /// message filtered out passes it to the nearest one still listed
    /// (the earlier one on a tie).
    fn refilter_keep_selection(&mut self) {
        let key = self
            .selected
            .and_then(|r| self.rows.get(r))
            .map(|&i| self.selection_key(i));
        self.refilter();
        if self.follow || self.rows.is_empty() {
            return;
        }
        let Some(key) = key else { return };
        let row_of =
            |k: &(u64, String)| self.rows.iter().position(|&i| self.selection_key(i) == *k);
        if let Some(r) = row_of(&key) {
            self.selected = Some(r);
            return;
        }
        let all: Vec<(u64, String)> = self
            .listed(false)
            .into_iter()
            .map(|i| self.selection_key(i))
            .collect();
        let Some(p) = all.iter().position(|k| *k == key) else {
            return;
        };
        let near = (1..all.len()).find_map(|d| {
            let before = p.checked_sub(d).and_then(|q| all.get(q)).and_then(row_of);
            before.or_else(|| all.get(p + d).and_then(row_of))
        });
        if let Some(r) = near {
            self.selected = Some(r);
        }
    }

    /// Rows in view after the filters.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// All records of the day in view.
    pub fn total(&self) -> usize {
        self.entries.len()
    }

    pub fn row(&self, r: usize) -> Option<&Entry> {
        self.rows.get(r).map(|&i| &self.entries[i])
    }

    /// Every entry of the day in view, filters or not, in time order.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The entry index of row `r` (for `received_times`).
    pub fn row_index(&self, r: usize) -> Option<usize> {
        self.rows.get(r).copied()
    }

    pub fn selected_row(&self) -> Option<usize> {
        self.selected
    }

    pub fn selected_entry(&self) -> Option<&Entry> {
        self.selected.and_then(|r| self.row(r))
    }

    pub fn select_row(&mut self, r: usize) {
        if self.rows.is_empty() {
            return;
        }
        self.selected = Some(r.min(self.rows.len() - 1));
        self.follow = self.follow && self.selected == Some(self.rows.len() - 1);
    }

    pub fn move_by(&mut self, d: isize) {
        if self.rows.is_empty() {
            return;
        }
        let cur = self.selected.unwrap_or(self.rows.len() - 1) as isize;
        let n = (cur + d).clamp(0, self.rows.len() as isize - 1) as usize;
        self.selected = Some(n);
        if d < 0 {
            self.follow = false;
        }
    }

    pub fn first(&mut self) {
        self.follow = false;
        if !self.rows.is_empty() {
            self.selected = Some(0);
        }
    }

    pub fn last(&mut self) {
        if !self.rows.is_empty() {
            self.selected = Some(self.rows.len() - 1);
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
        self.refilter_keep_selection();
    }

    pub fn clear_filters(&mut self) {
        self.query.clear();
        self.prefs.safety_only = false;
        self.prefs.sar_only = false;
        self.prefs.hide_text = false;
        self.refilter_keep_selection();
    }

    /// "message x of n".
    pub fn position_text(&self) -> String {
        match self.selected {
            Some(s) => format!("message {} of {}", s + 1, self.rows.len()),
            None => format!("{} messages", self.rows.len()),
        }
    }

    // ── alerts, notices ──────────────────────────────────────────────────

    pub fn alert(&self) -> Option<&AlertInfo> {
        self.alert.as_ref()
    }

    pub fn acknowledge_alert(&mut self) {
        self.alert = None;
    }

    pub fn notice(&mut self, text: String) {
        self.notices.push_back(text);
        while self.notices.len() > 8 {
            self.notices.pop_front();
        }
    }

    pub fn take_notice(&mut self) -> Option<String> {
        self.notices.pop_front()
    }

    pub fn take_effects(&mut self) -> Effects {
        std::mem::take(&mut self.effects)
    }

    // ── detail ───────────────────────────────────────────────────────────

    /// The selected record's header lines (label, value).
    pub fn detail_fields(&self) -> Option<Vec<(String, String)>> {
        let r = self.selected?;
        let i = self.rows[r];
        Some(detail_fields(
            &self.entries[i].rec,
            &self.tz,
            self.received_times(i),
        ))
    }

    /// The detail as saved and copied: the header, a blank line, the text.
    pub fn detail_text(&self) -> Option<String> {
        let f = self.detail_fields()?;
        let w = f.iter().map(|(k, _)| k.chars().count()).max().unwrap_or(0);
        let mut out = String::new();
        for (k, v) in f {
            out.push_str(&format!("{k:w$} : {v}\n"));
        }
        out.push('\n');
        out.push_str(&self.selected_entry()?.rec.text);
        Some(out)
    }

    pub fn default_save_path(&self) -> Option<PathBuf> {
        let r = &self.selected_entry()?.rec;
        let stamp = time::iso_utc(r.utc)
            .replace(['-', ':'], "")
            .trim_end_matches('Z')
            .to_string();
        let what = if r.kind == Kind::Message {
            r.id.replace('*', "x")
        } else {
            r.de.clone().unwrap_or_else(|| "text".into())
        };
        Some(
            self.dir
                .join(format!("{PROJECT}_{stamp}Z_{}_{what}.txt", r.khz)),
        )
    }

    pub fn save_selected(&self, path: &Path) -> Result<(), String> {
        let text = self.detail_text().ok_or("no message selected")?;
        if let Some(d) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
    }
}

impl Drop for NavtexService {
    /// Lines handed to the writer reach their file first.
    fn drop(&mut self) {
        self.flush_writer();
    }
}

impl std::fmt::Debug for NavtexService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NavtexService")
            .field("dir", &self.dir)
            .field("day", &self.day)
            .field("total", &self.total())
            .finish()
    }
}

/// The first line with text.
pub fn first_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
}

/// Whether a record matches the search: every word somewhere in its id,
/// station, call, subject, title or text (case-insensitive).
pub fn matches(query: &str, r: &Record) -> bool {
    if query.is_empty() {
        return true;
    }
    let mut hay = format!(
        "{} {} {} {} {} {}",
        r.id,
        record::subject(r.b2),
        r.de.as_deref().unwrap_or(""),
        r.title.as_deref().unwrap_or(""),
        r.text,
        r.khz
    );
    if let Some(s) = &r.st {
        hay.push_str(&format!(" {} {} {}", s.name, s.country, s.call));
    }
    let hay = hay.to_lowercase();
    query
        .split_whitespace()
        .all(|w| hay.contains(&w.to_lowercase()))
}

/// `GULF OF FINLAND` as `Gulf of Finland`.
pub fn title_case(s: &str) -> String {
    s.split(' ')
        .map(|w| {
            let lower = w.to_ascii_lowercase();
            if matches!(lower.as_str(), "of" | "the" | "de" | "la") {
                return lower;
            }
            let mut c = lower.chars();
            c.next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The header lines of a record's detail.
pub fn detail_fields(r: &Record, tz: &TimeZone, times: usize) -> Vec<(String, String)> {
    let mut f = Vec::new();
    let off = time::offset_at(tz, r.utc);
    let when = format!(
        "{} UTC ({} local), {} s",
        time::iso_utc(r.utc).replace('T', " ").trim_end_matches('Z'),
        time::local_time(r.utc, off),
        (r.end - r.utc).max(0)
    );
    f.push(("Received".into(), when));
    f.push(("Frequency".into(), format!("{} kHz", r.khz)));
    match r.kind {
        Kind::Message => {
            f.push(("Header".into(), format!("ZCZC {}", r.id)));
            f.push(("Subject".into(), record::subject(r.b2).into()));
            f.push((
                "Serial".into(),
                match r.nr {
                    Some(0) => "00 (always printed)".into(),
                    Some(n) => format!("{n:02}"),
                    None => "unreadable".into(),
                },
            ));
            f.push((
                "Complete".into(),
                if r.complete { "yes (NNNN)" } else { "no" }.into(),
            ));
            if times > 1 {
                f.push((
                    "Received".into(),
                    format!("{times} times (best copy shown)"),
                ));
            }
        }
        Kind::Text => {
            f.push(("Kind".into(), "free text (no NAVTEX header)".into()));
            if let Some(d) = &r.de {
                f.push(("From".into(), format!("DE {d}")));
            }
            if let Some(t) = &r.title {
                f.push(("Title".into(), t.clone()));
            }
        }
    }
    match &r.st {
        Some(s) => {
            let how = match s.how {
                How::Letter => "by its letter".to_string(),
                How::Slot => "by the time slot (letter unreadable)".to_string(),
                How::Call => "by its call".to_string(),
                How::Text => format!(
                    "letter read as {}, taken as the time slot's",
                    r.b1.map(String::from).unwrap_or_default()
                ),
                How::Name => "named in the text as the sender".to_string(),
            };
            let call = if s.call.is_empty() {
                String::new()
            } else {
                format!(" {}", s.call)
            };
            f.push((
                "Station".into(),
                format!("{}{call}, {} ({how})", s.name, s.country),
            ));
            f.push(("Position".into(), format!("{:.3} {:.3}", s.lat, s.lon)));
            if let Some(km) = s.km {
                f.push(("Distance".into(), format!("{km:.0} km")));
            }
            if !s.why.is_empty() {
                f.push(("Why".into(), s.why.clone()));
            }
        }
        None => {
            if let Some(b1) = r.b1 {
                f.push((
                    "Station".into(),
                    format!(
                        "unknown: letter {b1} on {} kHz fits no station of the table (none has it, or its waters are not the text's)",
                        r.khz
                    ),
                ));
            }
        }
    }
    if let Some(a) = &r.about {
        let at = format!("{:.2} {:.2}", a.pos.0, a.pos.1);
        f.push((
            "About".into(),
            match &a.name {
                Some(n) => format!("{} ({at})", title_case(n)),
                None => at,
            },
        ));
    }
    f.push((
        "Unreadable".into(),
        format!(
            "{} of {} characters ({:.1}%)",
            r.lost(),
            r.chars(),
            r.lost_pct()
        ),
    ));
    if let Some(file) = &r.file {
        f.push(("Recording".into(), file.clone()));
    }
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_795_600_689; // 2026-11-25 09:58:09 UTC

    fn tz() -> TimeZone {
        TimeZone::UTC
    }

    struct Tmp(PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn svc(name: &str) -> (Tmp, NavtexService) {
        let dir =
            std::env::temp_dir().join(format!("shellsdr-navtex-svc-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = NavtexService::new(
            dir.clone(),
            tz(),
            NavtexPrefs::default(),
            Some((54.687, 25.28)),
            NOW,
        );
        s.set_notifier(|_, _, _| {});
        (Tmp(dir), s)
    }

    fn o518() -> Origin {
        Origin {
            khz: 518.0,
            src: "NAVTEX 518.0 kHz".into(),
            file: None,
        }
    }

    fn send(s: &mut NavtexService, text: &str, t: f64) {
        for (i, ch) in text.chars().enumerate() {
            s.receive(&ch.to_string(), t + i as f64 * 0.14, o518());
        }
    }

    #[test]
    fn a_timed_out_message_says_where_it_went_and_save_live_keeps_the_live_text() {
        let (_t, mut s) = svc("timed-out");
        let t = NOW as f64;
        let msg = "ZCZC EA66\nMONDOLFO RADIO\nBOCCHE DI PORTO LIDO\nNNNN\n";
        send(&mut s, msg, t);
        assert_eq!(s.total(), 1);
        assert!(s.live().contains("-- in the list: EA66 --"), "{}", s.live());
        // the same message again, broken off: no new row, a copy
        send(&mut s, "ZCZC EA66\nMONDOLFO RADIO\nBOCCHE", t + 600.0);
        s.set_clock(t + 700.0);
        s.tick(NOW + 700);
        assert_eq!(s.len(), 1, "listed once");
        let live = s.live().to_string();
        assert!(
            live.ends_with(
                "-- in the list: EA66, incomplete, copy 2 (listed once; Every copy lists each) --\n"
            ),
            "{live}"
        );
        // all of it is in the list: nothing saved, the live text kept
        assert_eq!(s.save_live(), 0);
        assert_eq!(s.live(), live);
        // a few characters after it, too few for a free text: saved by hand
        send(&mut s, "DE SVO QSL", t + 800.0);
        s.set_clock(t + 900.0);
        s.tick(NOW + 900);
        assert_eq!(s.save_live(), 1);
        let last = &s.entries().last().unwrap().rec;
        assert_eq!(
            (last.kind, last.text.as_str()),
            (Kind::Text, "DE SVO QSL\n")
        );
        assert_eq!(last.de.as_deref(), Some("SVO"));
        assert_eq!(s.live(), "-- in the list: free text --\n");
    }

    #[test]
    fn the_live_text_is_saved_on_request_and_what_a_crash_left_is_taken_in() {
        let (tmp, mut s) = svc("held");
        let t = NOW as f64;
        send(
            &mut s,
            "CQ CQ CQ DE SVO SVO SVO NW PRESS\nATHENS NEWS AGENCY BULLETIN\n",
            t,
        );
        assert_eq!(s.total(), 0, "a free text is open, not in the list");
        // saved by hand: in the list and the day file, reception goes on
        assert_eq!(s.save_live(), 1);
        assert_eq!(s.total(), 1);
        assert_eq!(s.row(0).unwrap().rec.de.as_deref(), Some("SVO"));
        assert_eq!(s.live(), "-- in the list: free text --\n");
        send(
            &mut s,
            "ZCZC EA66\nMONDOLFO RADIO\nBOCCHE DI PORTO LIDO\n",
            t + 30.0,
        );
        assert_eq!(s.total(), 1);
        s.tick(NOW + 70);
        let held = tmp.0.join(HELD_FILE);
        assert!(held.exists());
        // the program is killed: no flush; the next one takes it in, once
        s.flush_writer();
        std::mem::forget(s);
        let mut next =
            NavtexService::new(tmp.0.clone(), tz(), NavtexPrefs::default(), None, NOW + 100);
        next.set_notifier(|_, _, _| {});
        let ids: Vec<String> = next.entries().iter().map(|e| e.rec.id.clone()).collect();
        assert_eq!(ids, vec!["".to_string(), "EA66".to_string()], "{ids:?}");
        let ea66 = &next.entries()[1].rec;
        assert!(!ea66.complete);
        assert_eq!(ea66.st.as_ref().map(|x| x.name.as_str()), Some("Mondolfo"));
        assert!(!held.exists());
        next.flush();
        let again =
            NavtexService::new(tmp.0.clone(), tz(), NavtexPrefs::default(), None, NOW + 200);
        assert_eq!(again.total(), 2, "taken in once");
    }

    #[test]
    fn a_vfo_turned_off_or_away_closes_what_it_had_open() {
        let (_tmp, mut s) = svc("vfos");
        let t = NOW as f64;
        for (vfo, khz) in [("A", 518.0), ("B", 490.0)] {
            let o = Origin {
                khz,
                src: format!("NAVTEX {khz:.1} kHz"),
                file: None,
            };
            for (i, ch) in "ZCZC EA01\nMONDOLFO RADIO\nTEST\n".chars().enumerate() {
                s.receive_from(vfo, &ch.to_string(), t + i as f64 * 0.14, o.clone());
            }
        }
        assert_eq!(s.total(), 0);
        // B moved to 518: closed; A still on: open
        s.keep_vfos(&[("A".into(), 518.0), ("B".into(), 518.0)]);
        assert_eq!(s.total(), 1);
        // A turned off
        s.keep_vfos(&[("B".into(), 518.0)]);
        assert_eq!(s.total(), 2);
        // reception stopped: nothing left open
        s.close_open();
        assert_eq!(s.total(), 2);
    }

    #[test]
    fn a_message_is_stored_with_its_station_and_distance() {
        let (_t, mut s) = svc("store");
        send(&mut s, "ZCZC UA12\nTALLINN NAV WARNING\nNNNN\n", NOW as f64);
        assert_eq!(s.len(), 1);
        let r = s.selected_entry().unwrap().rec.clone();
        assert_eq!(r.id, "UA12");
        let st = r.st.as_ref().unwrap();
        assert_eq!(st.name, "Tallinn");
        assert!((st.km.unwrap() - 540.0).abs() < 30.0, "{:?}", st.km);
        s.flush();
        let lines = std::fs::read_to_string(s.dir().join("2026-11-25.ndjson")).unwrap();
        assert_eq!(lines.lines().count(), 1);
        assert_eq!(Record::from_line(lines.lines().next().unwrap()).unwrap(), r);
        // our own line is not added again when the file is followed
        s.tick(NOW + 1);
        assert_eq!(s.total(), 1);
    }

    #[test]
    fn two_vfos_interleaved_each_frame_their_own_message() {
        let (_t, mut s) = svc("two-vfos");
        let o490 = Origin {
            khz: 490.0,
            src: "NAVTEX 490.0 kHz".into(),
            file: None,
        };
        let a: Vec<char> = "ZCZC UA12\nTALLINN NAV WARNING\nNNNN\n".chars().collect();
        let b: Vec<char> = "ZCZC OB08\nLOCAL WARNING\nNNNN\n".chars().collect();
        for i in 0..a.len().max(b.len()) {
            let t = NOW as f64 + i as f64 * 0.14;
            if let Some(c) = a.get(i) {
                s.receive_from("East", &c.to_string(), t, o518());
            }
            if let Some(c) = b.get(i) {
                s.receive_from("Local", &c.to_string(), t, o490.clone());
            }
        }
        assert_eq!(s.total(), 2, "both messages whole");
        let khz: Vec<(String, f64)> = (0..s.len())
            .map(|r| {
                let e = &s.entries[s.row_index(r).unwrap()].rec;
                (e.id.clone(), e.khz)
            })
            .collect();
        assert!(khz.contains(&("UA12".into(), 518.0)), "{khz:?}");
        assert!(khz.contains(&("OB08".into(), 490.0)), "{khz:?}");
        // the live text marks each VFO's run
        assert!(s.live().contains("[East 518.0] "), "{}", s.live());
        assert!(s.live().contains("[Local 490.0] "));
    }

    #[test]
    fn each_vfo_has_its_own_live_text_and_state() {
        let (_t, mut s) = svc("live-of");
        let o490 = Origin {
            khz: 490.0,
            src: "NAVTEX 490.0 kHz".into(),
            file: None,
        };
        s.receive_from("East", "ZCZC UA12\nTALLINN", NOW as f64, o518());
        s.receive_from("Local", "LOCAL NEWS", NOW as f64, o490);
        s.set_status_of("East", true, 3.0);
        s.set_status_of("Local", false, -2.0);
        assert_eq!(s.live_of("East"), "ZCZC UA12\nTALLINN");
        assert_eq!(s.live_of("Local"), "LOCAL NEWS");
        assert_eq!(s.live_of("Other"), "");
        assert_eq!(s.receiving_of("East").map(|r| r.0), Some("UA12"));
        assert_eq!(s.receiving_of("Local"), None);
        assert_eq!(s.status_of("East"), (true, 3.0));
        assert_eq!(s.status_of("Local"), (false, -2.0));
        assert_eq!(s.source_count(), 2);
    }

    #[test]
    fn one_vfos_live_text_is_as_it_came() {
        let (_t, mut s) = svc("one-vfo");
        s.receive_from("Master", "HELLO", NOW as f64, o518());
        assert_eq!(s.live(), "HELLO");
    }

    #[test]
    fn lines_written_by_others_are_followed_and_another_day_opened() {
        let (_t, mut s) = svc("follow");
        send(&mut s, "ZCZC UA12\nFIRST\nNNNN\n", NOW as f64);
        s.flush();
        let mut other = s.selected_entry().unwrap().rec.clone();
        other.id = "UE01".into();
        other.b2 = Some('E');
        other.nr = Some(1);
        let day = s.day_file();
        let mut f = std::fs::OpenOptions::new().append(true).open(&day).unwrap();
        writeln!(f, "{}", other.to_line()).unwrap();
        s.tick(NOW + 2);
        assert_eq!(s.total(), 2);
        // yesterday's file
        let y = s.dir().join("2026-11-24.ndjson");
        std::fs::write(&y, format!("{}\n", other.to_line())).unwrap();
        s.step_day(-1, NOW);
        assert_eq!(s.day(), ("2026-11-24", false));
        assert_eq!(s.total(), 1);
        s.step_day(1, NOW);
        assert_eq!(s.day(), ("2026-11-25", true));
        assert_eq!(s.total(), 2);
        s.step_day(1, NOW);
        assert_eq!(s.day().0, "2026-11-25", "no future days");
    }

    #[test]
    fn a_repeat_is_listed_once_with_its_best_copy() {
        let (_t, mut s) = svc("repeats");
        send(&mut s, "ZCZC UA12\nWR*CK IN P*SITION\nNNNN\n", NOW as f64);
        send(
            &mut s,
            "ZCZC UA12\nWRECK IN POSITION\nNNNN\n",
            NOW as f64 + 600.0,
        );
        send(
            &mut s,
            "ZCZC UA12\nWRECK IN *OSITION\nNNNN\n",
            NOW as f64 + 1200.0,
        );
        assert_eq!(s.total(), 3);
        assert_eq!(s.len(), 1);
        let i = s.row_index(0).unwrap();
        assert_eq!(s.entries[i].rec.text, "WRECK IN POSITION\n");
        assert_eq!(s.received_times(i), 3);
        assert!(s.detail_text().unwrap().contains("3 times"));
        let mut p = s.prefs().clone();
        p.every_copy = true;
        s.set_prefs(p);
        assert_eq!(s.len(), 3);
        // serial 00 is never merged
        send(&mut s, "ZCZC UA00\nALWAYS\nNNNN\n", NOW as f64 + 1800.0);
        send(&mut s, "ZCZC UA00\nALWAYS\nNNNN\n", NOW as f64 + 1900.0);
        let mut p = s.prefs().clone();
        p.every_copy = false;
        s.set_prefs(p);
        assert_eq!(s.len(), 3);
    }

    #[test]
    fn search_and_rescue_raises_an_alert_once() {
        let (_t, mut s) = svc("sar");
        send(&mut s, "ZCZC UD05\nPERSON OVERBOARD\nNNNN\n", NOW as f64);
        assert!(s.alert().unwrap().summary.contains("UD05"));
        assert!(s.take_effects().bell);
        s.acknowledge_alert();
        send(
            &mut s,
            "ZCZC UD05\nPERSON OVERBOARD\nNNNN\n",
            NOW as f64 + 600.0,
        );
        assert!(s.alert().is_none(), "a repeat does not alert again");
        send(&mut s, "ZCZC UE06\nFORECAST\nNNNN\n", NOW as f64 + 700.0);
        assert!(s.alert().is_none());
    }

    #[test]
    fn the_report_counts_new_messages_repeats_texts_and_stations() {
        let (_t, mut s) = svc("report");
        send(&mut s, "ZCZC UD05\nPERSON OVERBOARD\nNNNN\n", NOW as f64);
        send(
            &mut s,
            "ZCZC UD05\nPERSON OVERBOARD\nNNNN\n",
            NOW as f64 + 600.0,
        );
        send(&mut s, "ZCZC UE06\nFORECAST\nNNNN\n", NOW as f64 + 700.0);
        send(&mut s, "ZCZC UA00\nGALE\nNNNN\n", NOW as f64 + 800.0);
        send(&mut s, "ZCZC UA00\nGALE\nNNNN\n", NOW as f64 + 900.0);
        let r = s.take_reported();
        assert_eq!(r.messages, 4, "UD05, UE06 and UA00 twice: {r:?}");
        assert_eq!(r.repeats, 1);
        assert_eq!((r.safety, r.sar), (3, 1));
        assert_eq!(r.texts, 0);
        assert_eq!(r.alerts.len(), 1);
        assert!(
            r.alerts[0]
                .0
                .starts_with("SEARCH AND RESCUE UD05 Tallinn: PERSON"),
            "{:?}",
            r.alerts
        );
        assert_eq!(r.stations.iter().collect::<Vec<_>>(), ["Tallinn"]);
        assert_eq!(s.take_reported(), Reported::default(), "taken once");
        // another day in view: a repeat is still a repeat
        s.step_day(-1, NOW);
        send(
            &mut s,
            "ZCZC UD05\nPERSON OVERBOARD\nNNNN\n",
            NOW as f64 + 1000.0,
        );
        let r = s.take_reported();
        assert_eq!((r.messages, r.repeats), (0, 1));
    }

    #[test]
    fn a_day_is_chosen_by_its_date_and_listed_when_it_has_a_file() {
        let (_t, mut s) = svc("days");
        send(&mut s, "ZCZC UA12\nTALLINN NAV WARNING\nNNNN\n", NOW as f64);
        s.flush();
        let today = s.day().0.to_string();
        assert_eq!(s.day_dates(), std::slice::from_ref(&today));
        assert!(s.view_day("2026-13-01", NOW).is_err());
        assert!(s.view_day("2099-01-01", NOW).is_err(), "after today");
        s.view_day("2026-11-01", NOW).unwrap();
        assert_eq!(s.day(), ("2026-11-01", false));
        assert_eq!(s.len(), 0);
        s.view_day(&today, NOW).unwrap();
        assert_eq!((s.day().1, s.len()), (true, 1));
    }

    #[test]
    fn filters_and_search() {
        let (_t, mut s) = svc("filters");
        send(&mut s, "ZCZC UA01\nNAV WARNING WRECK\nNNNN\n", NOW as f64);
        send(
            &mut s,
            "ZCZC UE02\nFORECAST GALE\nNNNN\n",
            NOW as f64 + 100.0,
        );
        send(
            &mut s,
            "ZCZC UD03\nMAYDAY RELAY\nNNNN\n",
            NOW as f64 + 200.0,
        );
        send(
            &mut s,
            "CQ CQ CQ DE SVO SVO SVO NW PRESS\nDELTIO ENHMEROSHS NAYTILLOMENON\n",
            NOW as f64 + 300.0,
        );
        // the clock moves with the processor's status items
        s.set_clock(NOW as f64 + 500.0);
        s.tick(NOW + 500);
        assert_eq!(s.len(), 4);
        let text = s.row(3).unwrap();
        assert_eq!(text.rec.kind, Kind::Text);
        assert_eq!(text.rec.st.as_ref().unwrap().name, "Olympia Radio");
        let mut p = s.prefs().clone();
        p.safety_only = true;
        s.set_prefs(p.clone());
        assert_eq!(s.len(), 2);
        p.safety_only = false;
        p.sar_only = true;
        s.set_prefs(p.clone());
        assert_eq!(s.len(), 1);
        p.sar_only = false;
        p.hide_text = true;
        s.set_prefs(p);
        assert_eq!(s.len(), 3);
        s.clear_filters();
        s.set_query("gale");
        assert_eq!(s.len(), 1);
        s.set_query("olympia");
        assert_eq!(s.len(), 1);
        s.set_query("");
        assert_eq!(s.len(), 4);
    }

    #[test]
    fn a_filter_keeps_the_selected_message_or_passes_it_to_the_nearest() {
        let (_t, mut s) = svc("keep");
        send(&mut s, "ZCZC UA01\nNAV WARNING WRECK\nNNNN\n", NOW as f64);
        send(
            &mut s,
            "ZCZC UE02\nFORECAST GALE\nNNNN\n",
            NOW as f64 + 100.0,
        );
        send(
            &mut s,
            "ZCZC UD03\nMAYDAY RELAY\nNNNN\n",
            NOW as f64 + 200.0,
        );
        send(
            &mut s,
            "CQ CQ CQ DE SVO SVO SVO NW PRESS\nDELTIO ENHMEROSHS NAYTILLOMENON\n",
            NOW as f64 + 300.0,
        );
        s.set_clock(NOW as f64 + 500.0);
        s.tick(NOW + 500);
        let id = |s: &NavtexService| {
            s.selected_entry()
                .map(|e| e.rec.kind == Kind::Text || e.rec.b2 == Some('D'))
        };
        let mut p = s.prefs().clone();
        // a shown message stays selected through the filter going off and on
        s.select_row(2);
        p.safety_only = true;
        s.set_prefs(p.clone());
        assert_eq!((s.selected_row(), id(&s)), (Some(1), Some(true)));
        p.safety_only = false;
        s.set_prefs(p.clone());
        assert_eq!(
            (s.selected_row(), id(&s)),
            (Some(2), Some(true)),
            "the same message, among the others"
        );
        // a hidden one passes it to the nearest shown (the earlier on a tie)
        s.select_row(1);
        p.safety_only = true;
        s.set_prefs(p.clone());
        assert_eq!(s.selected_row(), Some(0));
        p.safety_only = false;
        s.set_prefs(p.clone());
        s.select_row(3);
        p.hide_text = true;
        s.set_prefs(p);
        assert_eq!((s.selected_row(), id(&s)), (Some(2), Some(true)));
    }

    #[test]
    fn the_detail_has_the_header_and_the_text() {
        let (_t, mut s) = svc("detail");
        send(&mut s, "ZCZC UA12\nWRECK IN POSITION\nNNNN\n", NOW as f64);
        let d = s.detail_text().unwrap();
        assert!(d.contains("Header     : ZCZC UA12"), "{d}");
        assert!(d.contains("Subject    : Navigational warning"));
        assert!(
            d.contains("Station    : Tallinn ESA, Estonia (by its letter)"),
            "{d}"
        );
        assert!(d.contains("Distance   : "));
        assert!(d.ends_with("\nWRECK IN POSITION\n"));
        let p = s.default_save_path().unwrap();
        assert!(
            p.ends_with("shellsdr-navtex_20261125T095809Z_518_UA12.txt"),
            "{p:?}"
        );
        s.save_selected(&p).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), d);
    }

    #[test]
    fn prefs_round_trip_through_settings() {
        let p = NavtexPrefs {
            safety_only: true,
            notifications: false,
            ..NavtexPrefs::default()
        };
        let mut s = Settings::new();
        p.write_to(&mut s);
        assert_eq!(NavtexPrefs::from_settings(&s), p);
        assert_eq!(
            NavtexPrefs::from_settings(&Settings::new()),
            NavtexPrefs::default()
        );
    }

    #[test]
    fn the_mondolfo_recording_becomes_one_message() {
        // receiver and framer together on a real recording, when present
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../navtex/examples/navtex_mondolfo.res11k025");
        let Ok(bytes) = std::fs::read(&p) else {
            eprintln!("skipped: {} not found", p.display());
            return;
        };
        let rate = 11_025.0;
        let iq: Vec<num_complex::Complex32> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let x = f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0;
                let ph = -std::f64::consts::TAU * 1000.0 * i as f64 / rate;
                num_complex::Complex32::new(ph.cos() as f32, ph.sin() as f32) * x
            })
            .collect();
        let (_t, mut s) = svc("mondolfo");
        let mut rx = crate::navtex::sitor::Receiver::new(rate);
        for (k, b) in iq.chunks(4096).enumerate() {
            let t = NOW as f64 + (k * 4096) as f64 / rate;
            let text = rx.process(b);
            s.receive(&text, t, o518());
        }
        s.flush();
        let msgs: Vec<&Record> = (0..s.len())
            .map(|r| &s.row(r).unwrap().rec)
            .filter(|r| r.kind == Kind::Message)
            .collect();
        assert_eq!(msgs.len(), 1, "{msgs:?}");
        assert_eq!(msgs[0].id, "EE39");
        assert!(msgs[0].text.contains("MONDOLFO RADIO"));
        assert!(msgs[0].lost_pct() < 1.0, "{}", msgs[0].lost_pct());
    }
}
