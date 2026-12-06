//! The Stations module (spec 54.3): the EiBi schedule loaded on a thread,
//! the stations at the active VFO's frequency (on air first, then the
//! nearest), search, `[Update]`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use super::{OnAir, Readme, Schedule};
use crate::bookmarks::model::UtcNow;
use crate::ui::text_input::TextInput;

/// Rows of the station list in the panel.
pub const LIST_ROWS: usize = 5;
/// The panel's content rows: buttons, Find, the list's heading, the list,
/// the selected station's line, the status line.
pub const MODULE_ROWS: u16 = 3 + LIST_ROWS as u16 + 2;

/// Lookup tolerance: 1 kHz on SW, 2 kHz on LW and MW (9 / 10 kHz
/// channels).
pub fn tolerance_khz(khz: f64) -> f64 {
    if khz < 3000.0 { 2.0 } else { 1.0 }
}

/// The persisted module.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StationsConfig {
    pub on: bool,
    pub lookup: bool,
    pub on_strip: bool,
    /// The schedule file (`freq-b26.txt`, `sked-b26.csv`).
    pub path: Option<String>,
    /// The page shows and takes times in local time (else UTC).
    pub local_time: bool,
}

impl Default for StationsConfig {
    fn default() -> Self {
        Self {
            on: true,
            lookup: true,
            on_strip: false,
            path: None,
            local_time: false,
        }
    }
}

/// The parsed files.
#[derive(Debug, Clone, Default)]
pub struct Loaded {
    pub schedule: Schedule,
    pub readme: Option<Readme>,
    pub path: PathBuf,
    /// Modification time and size when read.
    pub stamp: Option<(SystemTime, u64)>,
}

fn stamp(p: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// Read the schedule and the README next to it.
pub fn load(path: &Path) -> Result<Loaded, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let schedule = Schedule::parse(&super::decode(&bytes));
    if schedule.entries.is_empty() {
        return Err(format!("{}: no schedule lines", path.display()));
    }
    let readme = super::readme::find_next_to(path)
        .and_then(|p| std::fs::read(p).ok())
        .map(|b| Readme::parse(&super::decode(&b)));
    Ok(Loaded {
        schedule,
        readme,
        path: path.to_path_buf(),
        stamp: stamp(path),
    })
}

/// The module's rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StationsField {
    Buttons,
    Find,
    Items,
}

/// The first row's buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StationsButton {
    Lookup,
    Manager,
    Update,
}

impl StationsButton {
    pub const ALL: [StationsButton; 3] = [
        StationsButton::Lookup,
        StationsButton::Manager,
        StationsButton::Update,
    ];
}

/// What the app does for the module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StationsRequest {
    None,
    OpenPage,
    /// Tune the active VFO to entry `i`.
    Tune(usize),
    /// Copy entry `i` to bookmarks (the editor opens).
    Copy(usize),
    /// Ask for the schedule file.
    ChooseFile,
}

/// A station shown in a list.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    /// Index into the schedule's entries.
    pub entry: usize,
    pub air: OnAir,
    pub km: Option<f64>,
}

/// The page's filter fields (spec 54.11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageFind {
    Name,
    Language,
    /// On air at `HHMM` (UTC or local, as the page shows times).
    Time,
}

impl PageFind {
    pub const ALL: [PageFind; 3] = [PageFind::Name, PageFind::Language, PageFind::Time];

    fn step(self, dir: i32) -> Self {
        let i = Self::ALL.iter().position(|f| *f == self).unwrap_or(0) as i32;
        Self::ALL[(i + dir).rem_euclid(3) as usize]
    }
}

/// The Stations page (spec 54.4, 54.11).
#[derive(Debug)]
pub struct PageState {
    /// The selected row of the table.
    pub cursor: usize,
    /// The first row shown (the renderer keeps the cursor in view).
    pub scroll: std::cell::Cell<usize>,
    /// Name contains, case ignored.
    pub name: TextInput,
    /// A language code, or a part of its README name.
    pub language: TextInput,
    /// On air at this `HHMM`; empty with `at_now` off: any time.
    pub time: TextInput,
    /// On air now (the time field shows `now`).
    pub at_now: bool,
    /// The field being typed into.
    pub editing: Option<PageFind>,
}

impl Default for PageState {
    fn default() -> Self {
        Self {
            cursor: 0,
            scroll: Default::default(),
            name: TextInput::default(),
            language: TextInput::default(),
            time: TextInput::digits("", 4),
            at_now: false,
            editing: None,
        }
    }
}

impl PageState {
    pub fn input(&self, f: PageFind) -> &TextInput {
        match f {
            PageFind::Name => &self.name,
            PageFind::Language => &self.language,
            PageFind::Time => &self.time,
        }
    }

    fn input_mut(&mut self, f: PageFind) -> &mut TextInput {
        match f {
            PageFind::Name => &mut self.name,
            PageFind::Language => &mut self.language,
            PageFind::Time => &mut self.time,
        }
    }

    /// Start typing into `f` (the time field leaves `now`).
    pub fn begin(&mut self, f: PageFind) {
        self.editing = Some(f);
        if f == PageFind::Time && self.at_now {
            self.at_now = false;
            self.time.clear();
        }
    }

    /// Stop typing; Esc (`keep` false) clears the field.
    pub fn end(&mut self, keep: bool) {
        if let Some(f) = self.editing.take()
            && !keep
        {
            self.input_mut(f).clear();
            self.cursor = 0;
        }
    }

    /// The next or previous field (TAB, Shift+TAB while typing).
    pub fn next(&mut self, dir: i32) {
        if let Some(f) = self.editing {
            self.begin(f.step(dir));
        }
    }

    pub fn type_char(&mut self, c: char) {
        if let Some(f) = self.editing
            && self.input_mut(f).insert(c)
        {
            self.cursor = 0;
        }
    }

    /// A cursor or deleting key on the field being typed into.
    pub fn edit(&mut self, op: impl FnOnce(&mut TextInput) -> bool) {
        if let Some(f) = self.editing
            && op(self.input_mut(f))
        {
            self.cursor = 0;
        }
    }

    /// `[Now]`: on air now, or back to any time.
    pub fn toggle_now(&mut self) {
        self.at_now = !self.at_now;
        self.time.clear();
        if self.editing == Some(PageFind::Time) {
            self.editing = None;
        }
        self.cursor = 0;
    }

    /// Whether any filter is set.
    pub fn filtering(&self) -> bool {
        !self.name.is_empty() || !self.language.is_empty() || self.at_now || self.time.len() == 4
    }
}

/// The page's buttons, in order: `[File…]`, `[Update]`, the Lookup and
/// On strip checkboxes, the time zone (`Time: [UTC]`).
pub const PAGE_BUTTONS: [&str; 5] = ["[File…]", "[Update]", "Lookup", "On strip", "Time"];

/// The Stations module.
#[derive(Debug, Default)]
pub struct StationsModule {
    pub page: PageState,
    pub cfg: StationsConfig,
    pub data: Option<Arc<Loaded>>,
    /// What went wrong reading or updating, or what is going on.
    pub note: Option<String>,
    loading: Option<Receiver<Result<Loaded, String>>>,
    updating: Option<Receiver<Result<super::update::Downloaded, String>>>,
    /// Said once the downloaded schedule is read (the README not updated).
    after_load: Option<String>,
    field: Option<StationsField>,
    button: usize,
    pub filter: TextInput,
    filter_editing: bool,
    /// The list: the lookup's or the search's.
    shown: Vec<Shown>,
    cursor: usize,
    scroll: usize,
    /// The frequency the lookup list is for, and the minute it was made.
    at_khz: Option<f64>,
    minute: Option<UtcNow>,
    location: Option<(f64, f64)>,
    stale: bool,
    /// Local time's offset from UTC, minutes (set every tick).
    pub utc_offset_min: i32,
    /// The selected station the open page last followed.
    page_followed: Option<usize>,
}

impl StationsModule {
    pub fn new(cfg: StationsConfig) -> Self {
        let mut m = Self {
            cfg,
            ..Default::default()
        };
        if m.cfg.on {
            m.start_load();
        }
        m
    }

    pub fn field(&self) -> StationsField {
        self.field.unwrap_or(StationsField::Buttons)
    }

    pub fn button(&self) -> StationsButton {
        StationsButton::ALL[self.button.min(2)]
    }

    pub fn shown(&self) -> &[Shown] {
        &self.shown
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn scroll(&self) -> usize {
        self.scroll
    }

    /// The lookup list's frequency.
    pub fn at_khz(&self) -> Option<f64> {
        self.at_khz
    }

    pub fn is_loading(&self) -> bool {
        self.loading.is_some()
    }

    pub fn is_updating(&self) -> bool {
        self.updating.is_some()
    }

    pub fn is_filter_editing(&self) -> bool {
        self.filter_editing
    }

    /// Whether the list is the search's.
    pub fn searching(&self) -> bool {
        !self.filter.is_empty()
    }

    /// The selected station (its entry index).
    pub fn selected(&self) -> Option<usize> {
        self.shown.get(self.cursor).map(|s| s.entry)
    }

    /// Switch the module on (load) or off (drop everything).
    pub fn set_on(&mut self, on: bool) {
        self.cfg.on = on;
        if on {
            self.start_load();
        } else {
            self.data = None;
            self.loading = None;
            self.shown.clear();
            self.at_khz = None;
            self.note = None;
        }
    }

    /// The schedule file changed: read it.
    pub fn set_path(&mut self, path: String) {
        self.cfg.path = (!path.trim().is_empty()).then(|| path.trim().to_string());
        self.data = None;
        self.shown.clear();
        self.at_khz = None;
        if self.cfg.on {
            self.start_load();
        }
    }

    fn start_load(&mut self) {
        let Some(path) = self.cfg.path.clone() else {
            self.note = Some("no schedule file: Manager, F3".into());
            return;
        };
        let path = PathBuf::from(crate::app::expand_home(&path));
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("eibi-load".into())
            .spawn(move || {
                let _ = tx.send(load(&path));
            });
        match spawned {
            Ok(_) => {
                self.loading = Some(rx);
                self.note = Some("reading the schedule...".into());
            }
            Err(e) => self.note = Some(format!("cannot read: {e}")),
        }
    }

    /// `[Update]`: download the season of `today` next to the schedule
    /// (or into `~/ShellSDR/eibi`).
    pub fn start_update(&mut self, today: (i32, u32, u32)) {
        if self.updating.is_some() {
            return;
        }
        let dir = self
            .cfg
            .path
            .as_deref()
            .map(|p| PathBuf::from(crate::app::expand_home(p)))
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or_else(default_dir);
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("eibi-update".into())
            .spawn(move || {
                let _ = tx.send(super::update::download(&dir, today));
            });
        if spawned.is_ok() {
            self.updating = Some(rx);
            self.note = Some(format!(
                "downloading {}...",
                super::update::file_name(&super::update::season(today))
            ));
        }
    }

    /// Each UI turn: take what the threads finished, read the file again
    /// when it changed (`check_disk`, once a second), and keep the lookup
    /// list at `vfo_hz`.
    pub fn tick(
        &mut self,
        now: UtcNow,
        vfo_hz: u64,
        location: Option<(f64, f64)>,
        check_disk: bool,
    ) {
        if let Some(rx) = &self.updating {
            match rx.try_recv() {
                Ok(Ok(d)) => {
                    self.updating = None;
                    self.note = None;
                    self.after_load = d.readme_error.map(|e| format!("README not updated: {e}"));
                    self.set_path(d.path.display().to_string());
                }
                Ok(Err(e)) => {
                    self.updating = None;
                    self.note = Some(format!("update failed: {e}"));
                }
                Err(TryRecvError::Disconnected) => self.updating = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if !self.cfg.on {
            return;
        }
        if let Some(rx) = &self.loading {
            match rx.try_recv() {
                Ok(r) => {
                    self.loading = None;
                    match r {
                        Ok(l) => {
                            self.note = self.after_load.take();
                            self.data = Some(Arc::new(l));
                        }
                        Err(e) => self.note = Some(e),
                    }
                    self.stale = true;
                }
                Err(TryRecvError::Disconnected) => self.loading = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if check_disk
            && self.loading.is_none()
            && let Some(d) = &self.data
            && stamp(&d.path) != d.stamp
        {
            self.start_load();
        }
        if location != self.location {
            self.location = location;
            self.stale = true;
        }
        let khz = vfo_hz as f64 / 1000.0;
        let minute_changed = self.minute != Some(now);
        if self.searching() {
            if self.stale || minute_changed {
                self.refresh_search(now);
            }
        } else if self.cfg.lookup && (self.stale || minute_changed || self.at_khz != Some(khz)) {
            self.refresh_lookup(khz, now);
        }
        self.minute = Some(now);
        self.stale = false;
    }

    fn shown_for(&self, d: &Loaded, entries: Vec<usize>, now: UtcNow) -> Vec<Shown> {
        let s = &d.schedule;
        entries
            .into_iter()
            .map(|i| {
                let e = &s.entries[i];
                Shown {
                    entry: i,
                    air: s.on_air(e, now),
                    km: match (&d.readme, self.location) {
                        (Some(r), Some(loc)) => s.distance_km(e, r, loc, now),
                        _ => None,
                    },
                }
            })
            .collect()
    }

    fn refresh_lookup(&mut self, khz: f64, now: UtcNow) {
        let Some(d) = self.data.clone() else {
            self.shown.clear();
            return;
        };
        let moved = self.at_khz != Some(khz);
        let keep = self.selected();
        let near: Vec<usize> = d.schedule.near(khz, tolerance_khz(khz)).collect();
        let mut shown = self.shown_for(&d, near, now);
        // on air first, then the nearest, then by frequency offset
        shown.sort_by(|a, b| {
            b.air
                .cmp(&a.air)
                .then_with(|| {
                    a.km.unwrap_or(f64::MAX)
                        .total_cmp(&b.km.unwrap_or(f64::MAX))
                })
                .then_with(|| {
                    let off = |s: &Shown| (d.schedule.entries[s.entry].khz - khz).abs();
                    off(a).total_cmp(&off(b))
                })
        });
        self.shown = shown;
        self.at_khz = Some(khz);
        self.cursor = if moved {
            0
        } else {
            keep.and_then(|k| self.shown.iter().position(|s| s.entry == k))
                .unwrap_or(0)
        };
        self.clamp_scroll();
    }

    fn refresh_search(&mut self, now: UtcNow) {
        let Some(d) = self.data.clone() else {
            self.shown.clear();
            return;
        };
        let keep = self.selected();
        let found = d.schedule.find_name(self.filter.text());
        self.shown = self.shown_for(&d, found, now);
        self.cursor = keep
            .and_then(|k| self.shown.iter().position(|s| s.entry == k))
            .unwrap_or(0);
        self.clamp_scroll();
    }

    fn clamp_scroll(&mut self) {
        let n = self.shown.len();
        self.cursor = self.cursor.min(n.saturating_sub(1));
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        } else if self.cursor >= self.scroll + LIST_ROWS {
            self.scroll = self.cursor + 1 - LIST_ROWS;
        }
        self.scroll = self.scroll.min(n.saturating_sub(LIST_ROWS));
    }

    // ── Keys ─────────────────────────────────────────────────────────────

    pub fn up(&mut self) {
        match self.field() {
            StationsField::Items if self.cursor > 0 => {
                self.cursor -= 1;
                self.clamp_scroll();
            }
            StationsField::Items => self.field = Some(StationsField::Find),
            StationsField::Find => self.field = Some(StationsField::Buttons),
            StationsField::Buttons => {}
        }
    }

    pub fn down(&mut self) {
        match self.field() {
            StationsField::Buttons => self.field = Some(StationsField::Find),
            StationsField::Find => self.field = Some(StationsField::Items),
            StationsField::Items => {
                if self.cursor + 1 < self.shown.len() {
                    self.cursor += 1;
                    self.clamp_scroll();
                }
            }
        }
    }

    pub fn horizontal(&mut self, dir: i32) {
        if self.field() == StationsField::Buttons {
            self.button = (self.button as i32 + dir).clamp(0, 2) as usize;
        }
    }

    pub fn first(&mut self) {
        self.cursor = 0;
        self.clamp_scroll();
    }

    pub fn last(&mut self) {
        self.cursor = self.shown.len().saturating_sub(1);
        self.clamp_scroll();
    }

    pub fn page(&mut self, down: bool) {
        let step = LIST_ROWS - 1;
        self.cursor = if down {
            (self.cursor + step).min(self.shown.len().saturating_sub(1))
        } else {
            self.cursor.saturating_sub(step)
        };
        self.clamp_scroll();
    }

    /// ENTER on the focused row.
    pub fn enter(&mut self, today: (i32, u32, u32)) -> StationsRequest {
        match self.field() {
            StationsField::Buttons => self.press(self.button(), today),
            StationsField::Find => {
                self.begin_find();
                StationsRequest::None
            }
            StationsField::Items => self.tune_request(),
        }
    }

    pub fn press(&mut self, b: StationsButton, today: (i32, u32, u32)) -> StationsRequest {
        self.field = Some(StationsField::Buttons);
        self.button = StationsButton::ALL
            .iter()
            .position(|x| *x == b)
            .unwrap_or(0);
        match b {
            StationsButton::Lookup => {
                self.cfg.lookup = !self.cfg.lookup;
                self.stale = true;
                StationsRequest::None
            }
            StationsButton::Manager => StationsRequest::OpenPage,
            StationsButton::Update => {
                self.start_update(today);
                StationsRequest::None
            }
        }
    }

    pub fn select_field(&mut self, f: StationsField) {
        self.field = Some(f);
    }

    /// A click on list row `pos` (from the top of the list).
    pub fn click_row(&mut self, pos: usize) {
        self.field = Some(StationsField::Items);
        if pos < self.shown.len() {
            self.cursor = pos;
            self.clamp_scroll();
        }
    }

    pub fn tune_request(&self) -> StationsRequest {
        self.selected()
            .map_or(StationsRequest::None, StationsRequest::Tune)
    }

    pub fn copy_request(&self) -> StationsRequest {
        self.selected()
            .map_or(StationsRequest::None, StationsRequest::Copy)
    }

    /// The offset the page shows times in: local time's, or 0 for UTC.
    pub fn shown_offset(&self) -> i32 {
        if self.cfg.local_time {
            self.utc_offset_min
        } else {
            0
        }
    }

    /// The page's table: every station matching its filters (name,
    /// language, on air now or at a time), by frequency.
    pub fn page_list(&self, now: UtcNow) -> Vec<usize> {
        let Some(d) = &self.data else {
            return Vec::new();
        };
        let s = &d.schedule;
        let p = &self.page;
        let name = p.name.text().trim().to_lowercase();
        let lang = p.language.text().trim().to_lowercase();
        let at = if p.at_now {
            Some(now)
        } else {
            p.time
                .text()
                .parse::<u16>()
                .ok()
                .filter(|t| p.time.len() == 4 && t % 100 < 60 && *t < 2400)
                .map(|t| to_utc(t, self.shown_offset(), now))
        };
        (0..s.entries.len())
            .filter(|&i| {
                let e = &s.entries[i];
                (name.is_empty() || s.s(e.station).to_lowercase().contains(&name))
                    && (lang.is_empty() || s.speaks(e, &lang, d.readme.as_ref()))
                    && at.is_none_or(|t| s.on_air(e, t) != OnAir::No)
            })
            .collect()
    }

    /// The page's selected station.
    pub fn page_selected(&self, now: UtcNow) -> Option<usize> {
        self.page_list(now).get(self.page.cursor).copied()
    }

    /// Move the page's cursor by `delta` rows (clamped) in a table of `n`.
    pub fn page_move(&mut self, delta: i64, n: usize) {
        let last = n.saturating_sub(1) as i64;
        self.page.cursor = (self.page.cursor as i64 + delta).clamp(0, last) as usize;
    }

    /// The page's cursor onto `entry`, scrolled to the table's top. Filters
    /// that hide it are cleared, unless one is being typed into.
    pub fn page_select_entry(&mut self, entry: usize, now: UtcNow) {
        let mut pos = self.page_list(now).iter().position(|&e| e == entry);
        if pos.is_none() && self.page.filtering() && self.page.editing.is_none() {
            self.page.name.clear();
            self.page.language.clear();
            self.page.time.clear();
            self.page.at_now = false;
            pos = self.page_list(now).iter().position(|&e| e == entry);
        }
        if let Some(p) = pos {
            self.page.cursor = p;
            self.page.scroll.set(p);
        }
    }

    /// The open page follows the module's selected station: when it opens
    /// (`opening`) and whenever that selection changes (a click in the
    /// module's list, a new lookup after tuning). Moves in the page itself
    /// are left alone.
    pub fn page_follow(&mut self, now: UtcNow, opening: bool) {
        let sel = self.selected();
        if !opening && sel == self.page_followed {
            return;
        }
        self.page_followed = sel;
        if let Some(i) = sel {
            self.page_select_entry(i, now);
        }
    }

    // ── Find ─────────────────────────────────────────────────────────────

    pub fn begin_find(&mut self) {
        self.field = Some(StationsField::Find);
        self.filter_editing = true;
    }

    /// Leave the find field; Esc (`keep` false) clears it.
    pub fn end_find(&mut self, keep: bool) {
        self.filter_editing = false;
        if !keep {
            self.filter.clear();
        }
        self.at_khz = None;
        self.stale = true;
        if !self.filter.is_empty() {
            self.field = Some(StationsField::Items);
            self.cursor = 0;
            self.scroll = 0;
        }
    }

    pub fn find_char(&mut self, c: char) {
        self.filter.insert(c);
        self.stale = true;
    }

    pub fn find_backspace(&mut self) {
        self.filter.backspace();
        self.stale = true;
    }

    pub fn find_delete(&mut self) {
        self.filter.delete();
        self.stale = true;
    }

    /// The last line: the season and its stations, or what is going on.
    pub fn status(&self, today: (i32, u32, u32)) -> String {
        if !self.cfg.on {
            return "Off".into();
        }
        if let Some(n) = &self.note {
            return n.clone();
        }
        let Some(d) = &self.data else {
            return String::new();
        };
        let s = &d.schedule;
        let mut t = s.header.season.clone();
        if let Some((y, m, day)) = s.header.valid_until {
            const MON: [&str; 12] = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ];
            t = format!("{t} to {day} {} {y}", MON[(m as usize).clamp(1, 12) - 1]);
        }
        if s.expired(today) {
            t = format!("{t} EXPIRED");
        }
        let readme = if d.readme.is_none() {
            ", no README"
        } else {
            ""
        };
        format!("{t} ({}){readme}", s.entries.len())
            .trim_start()
            .to_string()
    }
}

/// `~/ShellSDR/eibi`, where `[Update]` puts the files when no schedule file
/// is set.
pub fn default_dir() -> PathBuf {
    directories::UserDirs::new()
        .map(|u| u.home_dir().join("ShellSDR").join("eibi"))
        .unwrap_or_else(|| PathBuf::from("eibi"))
}

/// Today's UTC date of `unix` seconds.
pub fn utc_date(unix: u64) -> (i32, u32, u32) {
    let z = (unix / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = (yoe + era * 400 + i64::from(m <= 2)) as i32;
    (y, m, d)
}

/// `hhmm` in a time `offset_min` from UTC, on today there (the day of
/// `now` in that time), as UTC; the weekday follows over midnight.
pub fn to_utc(hhmm: u16, offset_min: i32, now: UtcNow) -> UtcNow {
    let mins = |t: u16| i32::from(t / 100) * 60 + i32::from(t % 100);
    let local_now = mins(now.hhmm) + offset_min;
    let local_wd = i32::from(now.weekday) + local_now.div_euclid(1440);
    let utc = mins(hhmm) - offset_min;
    let wd = (local_wd + utc.div_euclid(1440)).rem_euclid(7) as u8;
    let m = utc.rem_euclid(1440);
    UtcNow {
        hhmm: (m / 60 * 100 + m % 60) as u16,
        weekday: wd,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "BC B26 - test
         Valid October 25, 2026 - March 28, 2027
765           0000-0900       CHN CNR5 Cross-Strait Radio  M   TWN         f
765           1620-0120       IRN IRIB Voice of I.R.Iran   A   ME          c
766           1000-1100       LTU Near Radio               LT  Eu
9420          0000-2400       GRC Voice of Greece          GR  Eu
";

    fn ready() -> StationsModule {
        let mut m = StationsModule::new(StationsConfig {
            on: true,
            lookup: true,
            on_strip: false,
            path: None,
            local_time: false,
        });
        let readme = Readme::parse(
            "   IV) Transmitter site codes.\n   CHN: f-Fuzhou 26N05-119E18\n   IRN: c-Kamalabad 35N46-51E27\n   LTU: Sitkunai 55N02-23E48\n",
        );
        m.data = Some(Arc::new(Loaded {
            schedule: Schedule::parse(TEXT),
            readme: Some(readme),
            ..Default::default()
        }));
        m.note = None;
        m
    }

    fn names(m: &StationsModule) -> Vec<String> {
        let d = m.data.as_ref().unwrap();
        m.shown()
            .iter()
            .map(|s| {
                d.schedule
                    .s(d.schedule.entries[s.entry].station)
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn the_lookup_follows_the_vfo_on_air_first_then_nearest() {
        let mut m = ready();
        let now = UtcNow {
            hhmm: 1030,
            weekday: 5,
        };
        m.tick(now, 765_000, Some((54.84, 23.83)), false);
        // at 10:30 Near Radio and CNR5 are off air, IRIB is... off too
        // (1620-0120); all off: the nearest first
        assert_eq!(
            names(&m),
            [
                "Near Radio",
                "IRIB Voice of I.R.Iran",
                "CNR5 Cross-Strait Radio"
            ]
        );
        assert!((15.0..30.0).contains(&m.shown()[0].km.unwrap()));
        let now = UtcNow {
            hhmm: 200,
            weekday: 5,
        };
        m.tick(now, 765_000, Some((54.84, 23.83)), false);
        assert_eq!(m.shown()[0].air, OnAir::Yes);
        assert_eq!(names(&m)[0], "CNR5 Cross-Strait Radio");
        m.tick(now, 9_420_000, None, false);
        assert_eq!(names(&m), ["Voice of Greece"]);
        assert_eq!(m.shown()[0].km, None, "no location, no distance");
        // lookup off: the list stays
        m.press(StationsButton::Lookup, (2026, 12, 4));
        m.tick(now, 765_000, None, false);
        assert_eq!(names(&m), ["Voice of Greece"]);
    }

    #[test]
    fn find_takes_over_the_list_and_esc_gives_it_back() {
        let mut m = ready();
        let now = UtcNow {
            hhmm: 200,
            weekday: 5,
        };
        m.tick(now, 9_420_000, None, false);
        m.begin_find();
        for c in "radio".chars() {
            m.find_char(c);
        }
        m.tick(now, 9_420_000, None, false);
        assert_eq!(names(&m), ["CNR5 Cross-Strait Radio", "Near Radio"]);
        m.end_find(true);
        assert_eq!(m.field(), StationsField::Items);
        m.down();
        assert_eq!(m.tune_request(), StationsRequest::Tune(m.shown()[1].entry));
        m.end_find(false);
        m.tick(now, 9_420_000, None, false);
        assert_eq!(names(&m), ["Voice of Greece"]);
    }

    #[test]
    fn off_drops_the_data() {
        let mut m = ready();
        m.set_on(false);
        assert!(m.data.is_none());
        assert_eq!(m.status((2026, 12, 4)), "Off");
        m.tick(UtcNow::default(), 765_000, None, false);
        assert!(m.shown().is_empty());
    }

    #[test]
    fn an_update_without_its_readme_still_switches_to_the_new_schedule() {
        let dir = std::env::temp_dir().join(format!("shellsdr-eibi-upd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("freq-a27.txt");
        std::fs::write(&p, TEXT).unwrap();
        let mut m = ready();
        let (tx, rx) = channel();
        tx.send(Ok(super::super::update::Downloaded {
            path: p.clone(),
            readme_error: Some("timed out".into()),
        }))
        .unwrap();
        m.updating = Some(rx);
        for _ in 0..200 {
            m.tick(UtcNow::default(), 765_000, None, false);
            if m.data.as_ref().is_some_and(|d| d.path == p) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(m.cfg.path.as_deref(), Some(p.to_str().unwrap()));
        assert_eq!(m.data.as_ref().unwrap().path, p);
        assert_eq!(m.status((2026, 12, 4)), "README not updated: timed out");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_status_line() {
        let m = ready();
        assert_eq!(m.status((2026, 12, 4)), "B26 to 28 Mar 2027 (4)");
        assert!(m.status((2027, 4, 1)).contains("EXPIRED"));
        assert_eq!(utc_date(1_796_342_400), (2026, 12, 4));
    }

    #[test]
    fn a_file_is_read_on_a_thread() {
        let dir = std::env::temp_dir().join(format!("shellsdr-eibi-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("freq-b26.txt");
        std::fs::write(&p, TEXT).unwrap();
        std::fs::write(
            dir.join("ReadMe.TXT"),
            "   II) Country codes.\n   LTU  Lithuania\n",
        )
        .unwrap();
        let mut m = StationsModule::new(StationsConfig {
            path: Some(p.display().to_string()),
            ..Default::default()
        });
        for _ in 0..200 {
            m.tick(UtcNow::default(), 766_000, None, false);
            if m.data.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let d = m.data.clone().expect("loaded");
        assert_eq!(d.schedule.entries.len(), 4);
        assert_eq!(d.readme.as_ref().unwrap().countries["LTU"], "Lithuania");
        assert_eq!(m.shown().len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_page_filters_by_name_language_and_time() {
        let mut m = ready();
        let now = UtcNow {
            hhmm: 2100,
            weekday: 5,
        };
        let names = |m: &StationsModule| -> Vec<String> {
            let s = &m.data.as_ref().unwrap().schedule;
            m.page_list(now)
                .iter()
                .map(|&i| s.s(s.entries[i].station).to_string())
                .collect()
        };
        let all = names(&m).len();
        m.page.begin(PageFind::Name);
        for c in "RADIO".chars() {
            m.page.type_char(c);
        }
        assert_eq!(names(&m), ["CNR5 Cross-Strait Radio", "Near Radio"]);
        m.page.next(1);
        assert_eq!(m.page.editing, Some(PageFind::Language));
        m.page.type_char('m');
        assert_eq!(names(&m), ["CNR5 Cross-Strait Radio"]);
        m.page.end(false);
        assert!(m.page.language.is_empty(), "Esc clears the field");
        // on air at a time typed in local time (UTC+2): 1230 local is
        // 1030 UTC, Near Radio's hour
        m.page.name.clear();
        m.cfg.local_time = true;
        m.utc_offset_min = 120;
        m.page.begin(PageFind::Time);
        for c in "1230".chars() {
            m.page.type_char(c);
        }
        m.page.end(true);
        assert!(
            names(&m).contains(&"Near Radio".to_string()),
            "{:?}",
            names(&m)
        );
        assert!(names(&m).len() < all);
        m.page.toggle_now();
        assert!(m.page.at_now && m.page.time.is_empty());
        assert!(
            !names(&m).contains(&"Near Radio".to_string()),
            "not at 2100"
        );
        m.page.toggle_now();
        assert_eq!(names(&m).len(), all);
    }

    #[test]
    fn times_typed_in_local_time_become_utc() {
        let fri = |hhmm| UtcNow { hhmm, weekday: 5 };
        assert_eq!(
            to_utc(1230, 120, fri(2100)),
            UtcNow {
                hhmm: 1030,
                weekday: 5
            }
        );
        // 2330 UTC Friday is 0130 Saturday at UTC+2: 0100 there is 2300 Friday UTC
        assert_eq!(
            to_utc(100, 120, fri(2330)),
            UtcNow {
                hhmm: 2300,
                weekday: 5
            }
        );
        // 0030 Friday at UTC-2 is 0230 UTC Friday
        assert_eq!(
            to_utc(30, -120, fri(1200)),
            UtcNow {
                hhmm: 230,
                weekday: 5
            }
        );
    }
}
