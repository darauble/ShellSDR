//! Regulars (SPECIFICATION.md 61): who is heard again and again.
//!
//! Each message service gives a [`Sighting`] per record (the identity, the
//! time, the channel, a position and a few tags for the detail). The
//! sightings of one local day are summed into a [`DaySummary`], kept as a
//! small file `<dir>/regulars/YYYY-MM-DD.json` beside the day files, so the
//! view reads a summary per day instead of every day file. A summary records
//! how long its day file was; a day file that has grown since (another
//! program appended to it) is counted again. [`merge`] adds the days of a
//! window into one [`Regular`] per identity; [`sort`], [`Show`] and
//! [`day_bar`] are what the view needs.
//!
//! Nothing here knows a service: it is generic over the identity (an MMSI,
//! an ICAO address, a station's name).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The summary file's format; a summary of another version is made again.
pub const SUMMARY_VERSION: u32 = 1;

/// One record's appearance of an identity.
#[derive(Debug, Clone, PartialEq)]
pub struct Sighting {
    /// The identity (an MMSI, an ICAO address, ...); never empty.
    pub key: String,
    /// UTC (s) and the local offset (s) the day file was chosen by.
    pub utc: i64,
    pub offset: i32,
    /// The channel (kHz), when the record has one.
    pub khz: Option<f64>,
    /// A position reported by or for it (lat, lon).
    pub pos: Option<(f64, f64)>,
    /// Free tags for the detail (`cat:distress`, `to:002570000`,
    /// `flight:EK123`, ...), counted.
    pub tags: Vec<String>,
}

/// One identity on one day.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DayEntry {
    /// Sightings that day.
    pub n: u32,
    /// The first and the last sighting (UTC s).
    pub first: i64,
    pub last: i64,
    /// Sightings by local hour (24).
    pub hours: Vec<u32>,
    /// Sightings by channel, the key the kHz as written (`2187.5`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub khz: BTreeMap<String, u32>,
    /// The last position: lat, lon, UTC s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pos: Option<(f64, f64, i64)>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tags: BTreeMap<String, u32>,
}

/// Every identity heard on one local day.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DaySummary {
    pub v: u32,
    /// The local date `YYYY-MM-DD`.
    pub date: String,
    /// The length of the day file when it was counted (bytes); counted
    /// again when the file's length differs.
    pub src_len: u64,
    pub ids: BTreeMap<String, DayEntry>,
}

impl DaySummary {
    pub fn new(date: &str) -> Self {
        Self {
            v: SUMMARY_VERSION,
            date: date.to_string(),
            ..Self::default()
        }
    }

    /// Count one sighting.
    pub fn add(&mut self, s: &Sighting) {
        if s.key.is_empty() {
            return;
        }
        let e = self.ids.entry(s.key.clone()).or_insert_with(|| DayEntry {
            first: s.utc,
            last: s.utc,
            hours: vec![0; 24],
            ..DayEntry::default()
        });
        e.n += 1;
        e.first = e.first.min(s.utc);
        e.last = e.last.max(s.utc);
        let hour = crate::dsc::time::civil(s.utc + i64::from(s.offset)).hour as usize;
        if e.hours.len() != 24 {
            e.hours.resize(24, 0);
        }
        e.hours[hour] += 1;
        if let Some(k) = s.khz.filter(|k| k.is_finite() && *k > 0.0) {
            *e.khz.entry(khz_key(k)).or_insert(0) += 1;
        }
        if let Some((lat, lon)) = s.pos
            && e.pos.is_none_or(|p| p.2 <= s.utc)
        {
            e.pos = Some((lat, lon, s.utc));
        }
        for t in &s.tags {
            *e.tags.entry(t.clone()).or_insert(0) += 1;
        }
    }

    /// The summary of a day file: `sightings` turns each line into the
    /// sightings it holds (none for a line of another kind). A missing file
    /// gives an empty summary.
    pub fn of_day_file(path: &Path, date: &str, sightings: impl Fn(&str) -> Vec<Sighting>) -> Self {
        let mut s = Self::new(date);
        let Ok(bytes) = std::fs::read(path) else {
            return s;
        };
        // only whole lines: one being written is counted when the file has
        // grown (the length kept is the whole file's, so a torn last line
        // does not make the day be counted at every look)
        let whole = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
        s.src_len = bytes.len() as u64;
        for line in bytes[..whole]
            .split(|&b| b == b'\n')
            .filter_map(|l| std::str::from_utf8(l).ok())
            .filter(|l| !l.trim().is_empty())
        {
            for x in sightings(line) {
                s.add(&x);
            }
        }
        s
    }

    /// A summary file read back; `None` if missing, unreadable or of
    /// another version.
    pub fn load(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let s: Self = serde_json::from_str(&text).ok()?;
        (s.v == SUMMARY_VERSION).then_some(s)
    }

    /// Write the summary (to a temporary file, then renamed, so a reader
    /// never sees half of it).
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let err = |e: std::io::Error| format!("{}: {e}", path.display());
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(err)?;
        }
        let text = serde_json::to_string(self).map_err(|e| e.to_string())?;
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        std::fs::write(&tmp, text).map_err(err)?;
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            err(e)
        })
    }
}

/// A channel as a summary key: kHz with at most one decimal, no trailing `.0`.
fn khz_key(k: f64) -> String {
    let r = (k * 10.0).round() / 10.0;
    if r.fract() == 0.0 {
        format!("{r:.0}")
    } else {
        format!("{r:.1}")
    }
}

/// The folder of the summaries in a message folder.
pub fn summary_dir(message_dir: &Path) -> PathBuf {
    message_dir.join("regulars")
}

/// The summary file of a day for a service (`dsc`, `hfdl`, ...): one per
/// service, as NAVTEX and RTTY may share a message folder.
pub fn summary_path(message_dir: &Path, service: &str, date: &str) -> PathBuf {
    summary_dir(message_dir).join(format!("{date}.{service}.json"))
}

/// The day file of a day (`<dir>/YYYY-MM-DD.ndjson`, as every service writes).
pub fn day_file_path(message_dir: &Path, date: &str) -> PathBuf {
    message_dir.join(format!("{date}.ndjson"))
}

/// The summary of a day, from its file if that is up to date, else counted
/// from the day file again (and saved with `save`: a past day; today's file
/// still grows, so it is counted each time and not written). A day with no
/// day file has an empty summary and no file is written for it.
pub fn summary_of_day(
    message_dir: &Path,
    service: &str,
    date: &str,
    save: bool,
    sightings: impl Fn(&str) -> Vec<Sighting>,
) -> DaySummary {
    let day = day_file_path(message_dir, date);
    let Ok(meta) = std::fs::metadata(&day) else {
        return DaySummary::new(date);
    };
    let path = summary_path(message_dir, service, date);
    if let Some(s) = DaySummary::load(&path)
        && s.date == date
        && s.src_len == meta.len()
    {
        return s;
    }
    let s = DaySummary::of_day_file(&day, date, sightings);
    if save {
        let _ = s.save(&path);
    }
    s
}

// ── dates ───────────────────────────────────────────────────────────────

/// The day number (days since 1970-01-01) of `YYYY-MM-DD`.
pub fn day_number(date: &str) -> Option<i64> {
    let b = date.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let y: i64 = date[0..4].parse().ok()?;
    let m: i64 = date[5..7].parse().ok()?;
    let d: i64 = date[8..10].parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// The date `YYYY-MM-DD` of a day number.
pub fn date_of(day: i64) -> String {
    crate::dsc::time::local_date(day * 86_400, 0)
}

/// The dates of a window of `days` days ending with `today`, today first.
pub fn window_dates(today: &str, days: u32) -> Vec<String> {
    let Some(t) = day_number(today) else {
        return Vec::new();
    };
    (0..i64::from(days)).map(|i| date_of(t - i)).collect()
}

// ── over the days ───────────────────────────────────────────────────────

/// One identity over a window of days.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Regular {
    pub key: String,
    /// Sightings in the window.
    pub count: u32,
    /// Sightings per day, index 0 today, 1 yesterday, ... (the window's length).
    pub per_day: Vec<u32>,
    /// The first and the last sighting in the window (UTC s).
    pub first: i64,
    pub last: i64,
    /// Sightings by local hour (24).
    pub hours: Vec<u32>,
    /// Sightings by channel.
    pub khz: BTreeMap<String, u32>,
    /// The last position: lat, lon, UTC s.
    pub pos: Option<(f64, f64, i64)>,
    pub tags: BTreeMap<String, u32>,
}

impl Regular {
    /// The identity as shown: the key without a scope prefix (`ac:`).
    pub fn id(&self) -> &str {
        self.key.split_once(':').map_or(&self.key, |(_, k)| k)
    }

    /// Days heard in the whole window.
    pub fn days_heard(&self) -> u32 {
        self.per_day.iter().filter(|&&n| n > 0).count() as u32
    }

    /// Days heard of the last `n` days (today included).
    pub fn days_of_last(&self, n: usize) -> u32 {
        self.per_day.iter().take(n).filter(|&&c| c > 0).count() as u32
    }

    /// The oldest day heard, as days ago (0 today).
    pub fn first_day_ago(&self) -> Option<usize> {
        self.per_day.iter().rposition(|&n| n > 0)
    }

    /// The newest day heard, as days ago.
    pub fn last_day_ago(&self) -> Option<usize> {
        self.per_day.iter().position(|&n| n > 0)
    }

    /// The distance of the last position from `home` (km).
    pub fn km_from(&self, home: Option<(f64, f64)>) -> Option<f64> {
        let (hl, ho) = home?;
        let (la, lo, _) = self.pos?;
        Some(crate::dsc::geo::distance_km(hl, ho, la, lo))
    }

    /// The tags with a prefix (`to:`), most counted first, without it.
    pub fn tags_of(&self, prefix: &str) -> Vec<(String, u32)> {
        let mut v: Vec<(String, u32)> = self
            .tags
            .iter()
            .filter_map(|(t, &n)| t.strip_prefix(prefix).map(|x| (x.to_string(), n)))
            .collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v
    }
}

/// The identities of a window: `days` summaries' worth ending with `today`.
/// A summary dated outside the window is left out.
pub fn merge(today: &str, days: u32, summaries: &[DaySummary]) -> Vec<Regular> {
    let Some(t) = day_number(today) else {
        return Vec::new();
    };
    let mut by: BTreeMap<&str, Regular> = BTreeMap::new();
    for s in summaries {
        let Some(ago) = day_number(&s.date).map(|d| t - d) else {
            continue;
        };
        if !(0..i64::from(days)).contains(&ago) {
            continue;
        }
        for (key, e) in &s.ids {
            let r = by.entry(key).or_insert_with(|| Regular {
                key: key.clone(),
                per_day: vec![0; days as usize],
                first: e.first,
                last: e.last,
                hours: vec![0; 24],
                ..Regular::default()
            });
            r.count += e.n;
            r.per_day[ago as usize] += e.n;
            r.first = r.first.min(e.first);
            r.last = r.last.max(e.last);
            for (h, n) in r.hours.iter_mut().zip(&e.hours) {
                *h += n;
            }
            for (k, n) in &e.khz {
                *r.khz.entry(k.clone()).or_insert(0) += n;
            }
            if let Some(p) = e.pos
                && r.pos.is_none_or(|q| q.2 <= p.2)
            {
                r.pos = Some(p);
            }
            for (k, n) in &e.tags {
                *r.tags.entry(k.clone()).or_insert(0) += n;
            }
        }
    }
    by.into_values().collect()
}

/// The order of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    /// Days heard, most first (then the count, then the last heard).
    #[default]
    Days,
    /// The count, most first.
    Count,
    /// Last heard, newest first.
    Last,
    /// First heard, newest first (the newcomers on top).
    First,
    /// Distance from home, nearest first; unknown last.
    Distance,
}

impl Sort {
    pub const ALL: [Sort; 5] = [
        Sort::Days,
        Sort::Count,
        Sort::Last,
        Sort::First,
        Sort::Distance,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Sort::Days => "days",
            Sort::Count => "count",
            Sort::Last => "last",
            Sort::First => "first",
            Sort::Distance => "km",
        }
    }

    /// The next order (a key cycles them).
    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|&s| s == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
}

/// Put `v` in the order `by`; ties by the key, so the order is stable.
pub fn sort(v: &mut [Regular], by: Sort, home: Option<(f64, f64)>) {
    use std::cmp::Ordering;
    let km = |r: &Regular| r.km_from(home);
    v.sort_by(|a, b| {
        let o = match by {
            Sort::Days => b
                .days_heard()
                .cmp(&a.days_heard())
                .then(b.count.cmp(&a.count))
                .then(b.last.cmp(&a.last)),
            Sort::Count => b.count.cmp(&a.count).then(b.last.cmp(&a.last)),
            Sort::Last => b.last.cmp(&a.last),
            Sort::First => b.first.cmp(&a.first),
            Sort::Distance => match (km(a), km(b)) {
                (Some(x), Some(y)) => x.total_cmp(&y),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            },
        };
        o.then_with(|| a.key.cmp(&b.key))
    });
}

/// Which identities are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Show {
    #[default]
    All,
    /// First heard in the last 7 days (nothing before in the window).
    New,
    /// Heard in the window, but not in the last 7 days.
    Gone,
}

impl Show {
    pub fn name(self) -> &'static str {
        match self {
            Show::All => "all",
            Show::New => "new this week",
            Show::Gone => "gone",
        }
    }

    pub fn passes(self, r: &Regular) -> bool {
        match self {
            Show::All => true,
            Show::New => r.first_day_ago().is_some_and(|d| d < 7),
            Show::Gone => r.days_of_last(7) == 0 && r.count > 0,
        }
    }
}

/// The rhythm of the last `n` days as block characters, the oldest on the
/// left, today on the right; a day not heard is a space. Scaled to the
/// busiest of those days.
pub fn day_bar(per_day: &[u32], n: usize) -> String {
    const BLOCKS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let days: Vec<u32> = (0..n)
        .rev()
        .map(|i| per_day.get(i).copied().unwrap_or(0))
        .collect();
    let max = days.iter().copied().max().unwrap_or(0);
    days.iter()
        .map(|&c| {
            if c == 0 {
                ' '
            } else {
                let level = (u64::from(c) * 8).div_ceil(u64::from(max)).clamp(1, 8);
                BLOCKS[level as usize - 1]
            }
        })
        .collect()
}

/// The 24 hours as block characters (00 on the left), scaled to the busiest.
pub fn hour_bar(hours: &[u32]) -> String {
    day_bar(&hours.iter().rev().copied().collect::<Vec<_>>(), 24)
}

// ── the book: what a view keeps ─────────────────────────────────────────

/// What a service gives for one day-file line.
pub type SightingsFn = fn(&str) -> Vec<Sighting>;

/// The periods the view offers (days).
pub const PERIODS: [u32; 4] = [7, 30, 90, 365];

/// How often an open Regulars view counts again (s).
pub const REFRESH_SECS: i64 = 30;

struct Job {
    rx: std::sync::mpsc::Receiver<Vec<DaySummary>>,
    done: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    total: usize,
    today: String,
    days: u32,
}

/// A service's Regulars: the days' summaries (counted on a worker), the
/// rows after the filters, the order and the selection (by identity, so a
/// recount keeps it).
pub struct RegularsBook {
    /// The service's name in the summary files.
    service: &'static str,
    sightings: SightingsFn,
    summaries: Vec<DaySummary>,
    today: String,
    all: Vec<Regular>,
    rows: Vec<usize>,
    selected: Option<String>,
    job: Option<Job>,
    counted_at: Option<i64>,
    pub sort: Sort,
    pub show: Show,
    pub days: u32,
    query: String,
    home: Option<(f64, f64)>,
    /// Only the keys with this prefix (`ac:`, `gs:`): a service counting two
    /// kinds of identity in one summary shows one kind at a time.
    scope: Option<&'static str>,
    /// The hours are UTC (the service's lines carry no local offset; NAVTEX
    /// and RTTY schedules are in UTC anyway).
    pub utc_hours: bool,
}

impl RegularsBook {
    pub fn new(service: &'static str, sightings: SightingsFn) -> Self {
        Self {
            service,
            sightings,
            summaries: Vec::new(),
            today: String::new(),
            all: Vec::new(),
            rows: Vec::new(),
            selected: None,
            job: None,
            counted_at: None,
            sort: Sort::Days,
            show: Show::All,
            days: 30,
            query: String::new(),
            home: None,
            scope: None,
            utc_hours: false,
        }
    }

    /// Show only the keys starting with `prefix` (None: all).
    pub fn set_scope(&mut self, prefix: Option<&'static str>) {
        if self.scope != prefix {
            self.scope = prefix;
            self.selected = None;
            self.refilter();
        }
    }

    pub fn scope(&self) -> Option<&'static str> {
        self.scope
    }

    fn in_scope(&self, r: &Regular) -> bool {
        self.scope.is_none_or(|p| r.key.starts_with(p))
    }

    /// Count the days of the period ending with `today` in `dir` again, on a
    /// worker (nothing if one is still counting).
    pub fn count(&mut self, dir: &Path, today: &str, now: i64) {
        if self.job.is_some() {
            return;
        }
        let dates = window_dates(today, self.days);
        let done = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (tx, rx) = std::sync::mpsc::channel();
        let service = self.service;
        let (dir, f, d2, today_s) = (
            dir.to_path_buf(),
            self.sightings,
            done.clone(),
            today.to_string(),
        );
        let total = dates.len();
        let spawned = std::thread::Builder::new()
            .name("regulars".into())
            .spawn(move || {
                let out: Vec<DaySummary> = dates
                    .iter()
                    .map(|d| {
                        let s = summary_of_day(&dir, service, d, *d != today_s, f);
                        d2.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        s
                    })
                    .collect();
                let _ = tx.send(out);
            });
        if spawned.is_ok() {
            self.job = Some(Job {
                rx,
                done,
                total,
                today: today.to_string(),
                days: self.days,
            });
            self.counted_at = Some(now);
        }
    }

    /// Count again when the view is open and the last count is
    /// [`REFRESH_SECS`] old (or there is none).
    pub fn keep_fresh(&mut self, dir: &Path, today: &str, now: i64) {
        let stale = self.counted_at.is_none_or(|t| now - t >= REFRESH_SECS) || today != self.today;
        if stale {
            self.count(dir, today, now);
        }
    }

    /// Forget everything (another folder): the next look counts again.
    pub fn reset(&mut self) {
        self.summaries.clear();
        self.all.clear();
        self.rows.clear();
        self.job = None;
        self.counted_at = None;
    }

    /// Take a finished count. Returns whether the rows changed.
    pub fn poll(&mut self) -> bool {
        let Some(job) = &self.job else {
            return false;
        };
        match job.rx.try_recv() {
            Ok(sums) => {
                let job = self.job.take().expect("a job");
                self.summaries = sums;
                self.today = job.today;
                self.all = merge(&self.today, job.days, &self.summaries);
                self.refilter();
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.job = None;
                false
            }
        }
    }

    /// Wait for the count (tests).
    pub fn wait(&mut self) {
        while self.job.is_some() {
            if !self.poll() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }

    /// Days counted of the days to count, while counting.
    pub fn progress(&self) -> Option<(usize, usize)> {
        self.job
            .as_ref()
            .map(|j| (j.done.load(std::sync::atomic::Ordering::Relaxed), j.total))
    }

    /// Whether anything was counted yet.
    pub fn counted(&self) -> bool {
        !self.today.is_empty()
    }

    /// The day the rows end with.
    pub fn today(&self) -> &str {
        &self.today
    }

    pub fn set_home(&mut self, home: Option<(f64, f64)>) {
        if self.home != home {
            self.home = home;
            self.refilter();
        }
    }

    pub fn home(&self) -> Option<(f64, f64)> {
        self.home
    }

    /// Sort, filter and search again, keeping the selected identity.
    fn refilter(&mut self) {
        sort(&mut self.all, self.sort, self.home);
        let q: Vec<String> = self
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        self.rows = self
            .all
            .iter()
            .enumerate()
            .filter(|(_, r)| self.in_scope(r))
            .filter(|(_, r)| self.show.passes(r))
            .filter(|(_, r)| {
                q.iter().all(|w| {
                    r.key.to_lowercase().contains(w)
                        || r.tags.keys().any(|t| t.to_lowercase().contains(w))
                })
            })
            .map(|(i, _)| i)
            .collect();
        let keep = self
            .selected
            .as_ref()
            .is_some_and(|k| self.rows.iter().any(|&i| self.all[i].key == *k));
        if !keep {
            self.selected = self.rows.first().map(|&i| self.all[i].key.clone());
        }
    }

    /// Rows after the filters.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Identities in the period and the scope (before the filters).
    pub fn total(&self) -> usize {
        self.all.iter().filter(|r| self.in_scope(r)).count()
    }

    pub fn row(&self, i: usize) -> Option<&Regular> {
        self.rows.get(i).map(|&j| &self.all[j])
    }

    pub fn selected_row(&self) -> Option<usize> {
        let k = self.selected.as_ref()?;
        self.rows.iter().position(|&i| self.all[i].key == *k)
    }

    pub fn selected(&self) -> Option<&Regular> {
        self.selected_row().and_then(|r| self.row(r))
    }

    pub fn select_row(&mut self, row: usize) {
        if let Some(r) = self.row(row) {
            self.selected = Some(r.key.clone());
        }
    }

    pub fn move_by(&mut self, delta: isize) {
        if self.rows.is_empty() {
            return;
        }
        let at = self.selected_row().unwrap_or(0) as isize;
        self.select_row((at + delta).clamp(0, self.rows.len() as isize - 1) as usize);
    }

    pub fn first(&mut self) {
        self.select_row(0);
    }

    pub fn last(&mut self) {
        self.select_row(self.rows.len().saturating_sub(1));
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn set_query(&mut self, q: &str) {
        self.query = q.trim().to_string();
        self.refilter();
    }

    pub fn next_sort(&mut self) {
        self.sort = self.sort.next();
        self.refilter();
    }

    pub fn next_show(&mut self) {
        self.show = match self.show {
            Show::All => Show::New,
            Show::New => Show::Gone,
            Show::Gone => Show::All,
        };
        self.refilter();
    }

    /// The next period; counted again at once.
    pub fn next_period(&mut self, dir: &Path, today: &str, now: i64) {
        let i = PERIODS.iter().position(|&d| d == self.days).unwrap_or(0);
        self.days = PERIODS[(i + 1) % PERIODS.len()];
        self.job = None;
        self.count(dir, today, now);
    }

    pub fn clear_filters(&mut self) {
        self.query.clear();
        self.show = Show::All;
        self.refilter();
    }
}

impl std::fmt::Debug for RegularsBook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegularsBook")
            .field("today", &self.today)
            .field("days", &self.days)
            .field("rows", &self.rows.len())
            .finish()
    }
}

/// When an identity was last heard, as the list says it: `today 10:41`,
/// `yesterday`, `5 days ago`.
pub fn last_heard_text(r: &Regular, tz: &crate::dsc::time::TimeZone) -> String {
    match r.last_day_ago() {
        Some(0) => {
            let off = crate::dsc::time::offset_at(tz, r.last);
            let t = crate::dsc::time::local_time(r.last, off);
            format!("today {}", &t[..5])
        }
        Some(1) => "yesterday".into(),
        Some(n) => format!("{n} days ago"),
        None => "--".into(),
    }
}

impl RegularsBook {
    /// Select the row of identity `key` (a GUI's table selects by key);
    /// nothing if it is not in the rows.
    pub fn select_key(&mut self, key: &str) {
        if let Some(row) = (0..self.len()).find(|&i| self.row(i).is_some_and(|r| r.key == key)) {
            self.select_row(row);
        }
    }
}

// ── the detail ──────────────────────────────────────────────────────────

/// A local date and time `YYYY-MM-DD HH:MM`.
fn local(utc: i64, tz: &crate::dsc::time::TimeZone) -> String {
    let off = crate::dsc::time::offset_at(tz, utc);
    format!(
        "{} {}",
        crate::dsc::time::local_date(utc, off),
        &crate::dsc::time::local_time(utc, off)[..5]
    )
}

/// The counted values of a tag prefix: `A (3), B (1)`, at most `n`.
pub fn counted(g: &Regular, prefix: &str, n: usize) -> String {
    let v = g.tags_of(prefix);
    let more = v.len().saturating_sub(n);
    let mut s = v
        .iter()
        .take(n)
        .map(|(t, c)| format!("{t} ({c})"))
        .collect::<Vec<_>>()
        .join(", ");
    if more > 0 {
        s.push_str(&format!(", {more} more"));
    }
    s
}

/// The detail of the selected identity: `id` the identity's label (`MMSI`),
/// `extra` the service's own fields after the common ones.
pub fn detail_fields(
    book: &RegularsBook,
    id: &str,
    who: &dyn Fn(&Regular) -> String,
    extra: &dyn Fn(&Regular) -> Vec<(String, String)>,
    tz: &crate::dsc::time::TimeZone,
) -> Option<Vec<(String, String)>> {
    let g = book.selected()?;
    let mut f = vec![
        (id.to_string(), g.id().to_string()),
        ("Who".into(), who(g)),
        (
            "Heard".into(),
            format!(
                "on {} of {} days ({} of the last 7), {} times",
                g.days_heard(),
                book.days,
                g.days_of_last(7),
                g.count
            ),
        ),
        ("First".into(), local(g.first, tz)),
        ("Last".into(), local(g.last, tz)),
        (
            "14 days".into(),
            format!("|{}| today on the right", day_bar(&g.per_day, 14)),
        ),
        (
            "Hours".into(),
            format!(
                "|{}| 00 to 23 {}",
                hour_bar(&g.hours),
                if book.utc_hours { "UTC" } else { "local" }
            ),
        ),
    ];
    let mut ch: Vec<(&String, &u32)> = g.khz.iter().collect();
    ch.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    if !ch.is_empty() {
        f.push((
            "Channels".into(),
            ch.iter()
                .take(6)
                .map(|(k, n)| format!("{k} kHz ({n})"))
                .collect::<Vec<_>>()
                .join(", "),
        ));
    }
    if let Some((lat, lon, t)) = g.pos {
        let km = g
            .km_from(book.home())
            .map_or_else(String::new, |k| format!(", {k:.0} km away"));
        f.push((
            "Position".into(),
            format!("{lat:.4}, {lon:.4}{km} (as of {})", local(t, tz)),
        ));
    }
    f.extend(extra(g));
    Some(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    const UTC0: i64 = 1_796_083_200; // 2026-12-01T00:00:00Z

    fn s(key: &str, utc: i64) -> Sighting {
        Sighting {
            key: key.into(),
            utc,
            offset: 7200,
            khz: Some(2187.5),
            pos: None,
            tags: Vec::new(),
        }
    }

    fn dir(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("shellsdr-regulars-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn dates_go_both_ways() {
        assert_eq!(day_number("1970-01-01"), Some(0));
        assert_eq!(day_number("2026-12-01"), Some(UTC0 / 86_400));
        assert_eq!(date_of(UTC0 / 86_400), "2026-12-01");
        assert_eq!(day_number("2026-13-01"), None);
        assert_eq!(day_number("20261201"), None);
        assert_eq!(
            window_dates("2026-03-01", 3),
            ["2026-03-01", "2026-02-28", "2026-02-27"]
        );
    }

    #[test]
    fn a_day_counts_each_identity_with_its_hours_channels_position_and_tags() {
        let mut d = DaySummary::new("2026-12-01");
        let mut a = s("277123000", UTC0 + 3600); // 03 local
        a.tags = vec!["cat:routine".into(), "to:002770330".into()];
        d.add(&a);
        let mut b = s("277123000", UTC0 + 7200);
        b.khz = Some(8414.5);
        b.pos = Some((55.7, 21.1));
        b.tags = vec!["cat:routine".into()];
        d.add(&b);
        d.add(&s("", UTC0)); // no identity: not counted
        let e = &d.ids["277123000"];
        assert_eq!(d.ids.len(), 1);
        assert_eq!((e.n, e.first, e.last), (2, UTC0 + 3600, UTC0 + 7200));
        assert_eq!((e.hours[3], e.hours[4]), (1, 1));
        assert_eq!(e.khz["2187.5"], 1);
        assert_eq!(e.khz["8414.5"], 1);
        assert_eq!(e.pos, Some((55.7, 21.1, UTC0 + 7200)));
        assert_eq!(e.tags["cat:routine"], 2);
        assert_eq!(khz_key(2182.0), "2182");
    }

    fn lines(l: &str) -> Vec<Sighting> {
        // "key utc"
        let mut it = l.split_whitespace();
        match (it.next(), it.next().and_then(|t| t.parse().ok())) {
            (Some(k), Some(t)) => vec![s(k, t)],
            _ => Vec::new(),
        }
    }

    #[test]
    fn a_day_file_is_summarized_once_and_again_when_it_grows() {
        let d = dir("grow");
        let day = day_file_path(&d, "2026-12-01");
        std::fs::write(
            &day,
            format!("A {UTC0}\nnot a record\nB {UTC0}\nA {}\nC 1", UTC0 + 60),
        )
        .unwrap();
        let one = summary_of_day(&d, "t", "2026-12-01", true, lines);
        // the unfinished last line is left for later
        assert_eq!(one.ids.keys().collect::<Vec<_>>(), ["A", "B"]);
        assert_eq!(one.ids["A"].n, 2);
        assert!(summary_path(&d, "t", "2026-12-01").exists());
        // read back from the file, not counted again
        let again = summary_of_day(&d, "t", "2026-12-01", true, |_| panic!("counted again"));
        assert_eq!(again, one);
        // another program appended: counted again
        std::fs::write(
            &day,
            format!("A {UTC0}\nB {UTC0}\nA {}\nC {UTC0}\n", UTC0 + 60),
        )
        .unwrap();
        let grown = summary_of_day(&d, "t", "2026-12-01", true, lines);
        assert_eq!(grown.ids.len(), 3);
        // no day file: empty, and nothing written
        assert!(
            summary_of_day(&d, "t", "2026-11-30", true, lines)
                .ids
                .is_empty()
        );
        assert!(!summary_path(&d, "t", "2026-11-30").exists());
        // a summary of another version is not used
        let mut old = grown.clone();
        old.v = 0;
        old.save(&summary_path(&d, "t", "2026-12-01")).unwrap();
        assert_eq!(DaySummary::load(&summary_path(&d, "t", "2026-12-01")), None);
        std::fs::remove_dir_all(d).unwrap();
    }

    fn day(date: &str, ids: &[(&str, u32)]) -> DaySummary {
        let mut d = DaySummary::new(date);
        let t = day_number(date).unwrap() * 86_400 + 36_000;
        for &(k, n) in ids {
            for i in 0..n {
                d.add(&s(k, t + i64::from(i)));
            }
        }
        d
    }

    #[test]
    fn the_days_merge_into_one_row_per_identity() {
        let sums = [
            day("2026-12-08", &[("A", 3), ("B", 1)]),
            day("2026-12-07", &[("A", 1)]),
            day("2026-11-20", &[("A", 2), ("C", 5)]),
            day("2026-10-01", &[("A", 9)]), // outside 30 days
        ];
        let v = merge("2026-12-08", 30, &sums);
        let a = v.iter().find(|r| r.key == "A").unwrap();
        assert_eq!(a.count, 6);
        assert_eq!(a.days_heard(), 3);
        assert_eq!(a.days_of_last(7), 2);
        assert_eq!((a.per_day[0], a.per_day[1], a.per_day[18]), (3, 1, 2));
        assert_eq!(a.first_day_ago(), Some(18));
        assert_eq!(a.last_day_ago(), Some(0));
        assert_eq!(a.hours.iter().sum::<u32>(), 6);
        assert_eq!(v.len(), 3);
    }

    #[test]
    fn sorts_and_filters() {
        let sums = [
            day("2026-12-08", &[("A", 1), ("B", 9), ("N", 1)]),
            day("2026-12-07", &[("A", 1), ("N", 1)]),
            day("2026-12-06", &[("A", 1)]),
            day("2026-11-20", &[("A", 1)]),
            day("2026-11-19", &[("G", 4)]),
        ];
        let mut v = merge("2026-12-08", 30, &sums);
        sort(&mut v, Sort::Days, None);
        let keys = |v: &[Regular]| v.iter().map(|r| r.key.clone()).collect::<Vec<_>>();
        assert_eq!(keys(&v), ["A", "N", "B", "G"]);
        sort(&mut v, Sort::Count, None);
        assert_eq!(keys(&v)[0], "B");
        sort(&mut v, Sort::First, None);
        assert_eq!(keys(&v)[2..], ["A", "G"], "the first heard last");
        let new: Vec<_> = v
            .iter()
            .filter(|r| Show::New.passes(r))
            .map(|r| r.key.as_str())
            .collect();
        assert_eq!(new.len(), 2);
        assert!(new.contains(&"B") && new.contains(&"N"));
        let gone: Vec<_> = v
            .iter()
            .filter(|r| Show::Gone.passes(r))
            .map(|r| r.key.as_str())
            .collect();
        assert_eq!(gone, ["G"]);
        assert_eq!(Sort::Distance.next(), Sort::Days);
    }

    #[test]
    fn distance_sorts_the_known_positions_first() {
        let mut near = DaySummary::new("2026-12-08");
        let mut a = s("near", UTC0);
        a.pos = Some((55.0, 21.0));
        near.add(&a);
        let mut b = s("far", UTC0);
        b.pos = Some((40.0, -70.0));
        near.add(&b);
        near.add(&s("none", UTC0));
        let mut v = merge("2026-12-08", 7, &[near]);
        sort(&mut v, Sort::Distance, Some((54.7, 25.3)));
        assert_eq!(
            v.iter().map(|r| r.key.as_str()).collect::<Vec<_>>(),
            ["near", "far", "none"]
        );
        assert!(v[0].km_from(Some((54.7, 25.3))).unwrap() < 300.0);
    }

    #[test]
    fn the_book_counts_on_a_worker_and_keeps_the_selection() {
        let d = dir("book");
        std::fs::write(
            day_file_path(&d, "2026-12-08"),
            format!("A {UTC0}\nB {UTC0}\nB {UTC0}\n"),
        )
        .unwrap();
        std::fs::write(day_file_path(&d, "2026-12-07"), format!("A {UTC0}\n")).unwrap();
        let mut b = RegularsBook::new("t", lines);
        b.count(&d, "2026-12-08", 100);
        b.wait();
        assert_eq!(b.today(), "2026-12-08");
        assert_eq!(b.len(), 2);
        assert_eq!(b.row(0).unwrap().key, "A", "two days before two calls");
        assert!(
            summary_path(&d, "t", "2026-12-07").exists(),
            "a past day is kept"
        );
        assert!(
            !summary_path(&d, "t", "2026-12-08").exists(),
            "today is not"
        );
        b.select_row(1);
        b.next_sort();
        assert_eq!(
            b.selected().unwrap().key,
            "B",
            "the selection follows the identity"
        );
        b.set_query("zzz");
        assert!(b.is_empty() && b.selected().is_none());
        b.clear_filters();
        assert_eq!(b.len(), 2);
        // fresh for REFRESH_SECS
        b.keep_fresh(&d, "2026-12-08", 110);
        assert!(b.progress().is_none());
        b.keep_fresh(&d, "2026-12-08", 100 + REFRESH_SECS);
        assert!(b.progress().is_some());
        b.wait();
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_scope_shows_one_kind_of_identity() {
        let d = dir("scope");
        std::fs::write(
            day_file_path(&d, "2026-12-08"),
            format!("ac:A {UTC0}\ngs:G {UTC0}\nac:B {UTC0}\n"),
        )
        .unwrap();
        let mut b = RegularsBook::new("t", lines);
        b.count(&d, "2026-12-08", 0);
        b.wait();
        assert_eq!(b.len(), 3);
        b.set_scope(Some("gs:"));
        assert_eq!((b.len(), b.total()), (1, 1));
        assert_eq!(b.selected().unwrap().id(), "G");
        b.set_scope(Some("ac:"));
        assert_eq!(b.total(), 2);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_bars_show_the_rhythm() {
        // today 8, yesterday nothing, two days ago 1
        assert_eq!(day_bar(&[8, 0, 1], 3), "▁ █");
        assert_eq!(day_bar(&[], 3), "   ");
        let mut h = vec![0; 24];
        h[0] = 2;
        h[23] = 1;
        let bar = hour_bar(&h);
        assert_eq!(bar.chars().count(), 24);
        assert!(bar.starts_with('█') && bar.ends_with('▄'));
    }

    #[test]
    fn tags_by_prefix_most_first() {
        let mut d = DaySummary::new("2026-12-08");
        let mut a = s("A", UTC0);
        a.tags = vec!["to:X".into(), "to:Y".into(), "cat:routine".into()];
        d.add(&a);
        a.tags = vec!["to:Y".into()];
        d.add(&a);
        let v = merge("2026-12-08", 1, &[d]);
        assert_eq!(
            v[0].tags_of("to:"),
            [("Y".to_string(), 2), ("X".to_string(), 1)]
        );
    }
}
