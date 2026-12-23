//! Plugin types in the app (0.6.2-b, spec 47.8-47.10): one service per
//! plugin type that has one, started while a VFO of the type is active or
//! enabled; its records (the day files ShellSDR writes for it), its view
//! (tabs, status, banner, F-keys, menus, letters), the commands the keys
//! and menus send it, and the effects it answers with.

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::Value;
use shellsdr_plugin::view::Level as BannerLevel;
use shellsdr_plugin::{
    Command, Effect, Menu, MenuItem, RecordLayout, Rows, TabKind, VfoInfo, View, Viewport,
};

use crate::app::{AppState, PromptTarget};
use crate::report::model::{Category, Level};
use crate::vfo::types::DataItem;
use crate::vfo::types::plugin::service::{HostOut, HostSetup, PluginService, dirs_for};
use crate::vfo::types::plugin::{self, PluginType};

/// How long a notice stays (s).
const NOTICE_SECS: u64 = 6;
/// Values per field the Filter menu offers.
const FILTER_VALUES: usize = 12;
/// The F-keys of a view that gives none.
const FKEYS: [(u8, &str, &str); 6] = [
    (1, "Help", "help"),
    (3, "View", "next_tab"),
    (6, "Detail", "detail"),
    (7, "Search", "search"),
    (8, "Follow", "follow"),
    (9, "Menu", "menu"),
];

/// One day of a type's records, read from its day file and followed.
#[derive(Debug, Default)]
pub struct Book {
    dir: PathBuf,
    /// `YYYY-MM-DD`.
    day: String,
    /// The day shown is today's (new records come in).
    today: bool,
    offset: u64,
    partial: String,
    pub records: Vec<Value>,
}

impl Book {
    /// The day `day` of the folder `dir`.
    pub fn open(dir: &Path, day: &str, today: bool) -> Self {
        let mut b = Self {
            dir: dir.to_path_buf(),
            day: day.to_string(),
            today,
            ..Self::default()
        };
        b.follow();
        b
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn day(&self) -> &str {
        &self.day
    }

    pub fn is_today(&self) -> bool {
        self.today
    }

    fn path(&self) -> PathBuf {
        self.dir.join(format!("{}.ndjson", self.day))
    }

    /// Read what was written since the last call; the records added.
    pub fn follow(&mut self) -> usize {
        let Ok(mut f) = std::fs::File::open(self.path()) else {
            return 0;
        };
        let len = f.metadata().map_or(0, |m| m.len());
        if len < self.offset {
            // the file was replaced: read it again
            self.offset = 0;
            self.partial.clear();
            self.records.clear();
        }
        if len == self.offset || f.seek(SeekFrom::Start(self.offset)).is_err() {
            return 0;
        }
        let mut bytes = Vec::new();
        if f.read_to_end(&mut bytes).is_err() {
            return 0;
        }
        self.offset += bytes.len() as u64;
        self.partial.push_str(&String::from_utf8_lossy(&bytes));
        let before = self.records.len();
        while let Some(i) = self.partial.find('\n') {
            let line: String = self.partial.drain(..=i).collect();
            if let Ok(v @ Value::Object(_)) = serde_json::from_str::<Value>(line.trim()) {
                self.records.push(v);
            }
        }
        self.records.len() - before
    }
}

/// The text of a record's field for a column or the detail.
pub fn field_text(rec: &Value, field: &str, offset: i32) -> String {
    match rec.get(field) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) if field == "utc" => crate::dsc::time::parse_iso_utc(s)
            .map(|u| crate::dsc::time::local_time(u, offset))
            .unwrap_or_else(|| s.clone()),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => if *b { "yes" } else { "no" }.into(),
        Some(v) => v.to_string(),
    }
}

/// Which part of the view has the keys.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PluginPart {
    #[default]
    List,
    Detail,
}

/// The view's state that is ShellSDR's.
#[derive(Debug, Default)]
pub struct PluginUi {
    pub part: PluginPart,
    pub detail_open: bool,
    pub list_top: usize,
    pub list_rows: usize,
    pub detail_scroll: usize,
    pub detail_rows: usize,
    /// The selected row of the list (None: the newest, followed).
    pub sel: Option<usize>,
    /// The open F9 menu: (title, item).
    pub menu: Option<(usize, usize)>,
    pub notice: Option<(String, u64)>,
    /// The search (any field contains it, case ignored).
    pub query: String,
    /// The Filter menu's choice: (field, value).
    pub filter: Option<(String, String)>,
    /// The tab the user chose (None: the plugin's).
    pub tab: Option<String>,
    /// The plugin command a prompt answers.
    pub pending: Option<String>,
    /// A table's cursor (row index) and the key under it, kept across
    /// updates (0.6.3-b).
    pub row_sel: usize,
    pub row_key: Option<String>,
    /// A text tab's top line (None: the tail, followed).
    pub text_top: Option<usize>,
    /// A plot's marker picked to be moved.
    pub marker_pick: Option<String>,
}

/// A plugin type's running service with its records and view state.
pub struct PluginSvc {
    pub svc: PluginService,
    pub book: Book,
    pub ui: PluginUi,
    /// The alert banner the bell rang for.
    rung: Option<String>,
    /// The pictures the service made (0.6.3-b).
    pub pictures: BTreeMap<String, crate::plugin_tabs::Picture>,
}

/// The plugin types' services.
#[derive(Default)]
pub struct Plugins {
    /// ShellSDR's configuration folder (the plugins' preferences go to its
    /// `plugins/`); None: the standard one.
    pub config_dir: Option<PathBuf>,
    pub running: BTreeMap<&'static str, PluginSvc>,
    /// Types whose failure was reported.
    reported: Vec<&'static str>,
    bell: bool,
    /// The newest status frame of each (type, VFO): the channels tab.
    pub status: BTreeMap<(String, String), Vec<u8>>,
    /// The plugin plots' rows per (type, VFO, plot id).
    pub plots: BTreeMap<(String, String, String), crate::plugin_tabs::PlotRows>,
}

impl std::fmt::Debug for Plugins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plugins")
            .field("running", &self.running.keys().collect::<Vec<_>>())
            .finish()
    }
}

fn local_offset(utc: i64) -> i32 {
    crate::dsc::time::offset_at(&crate::dsc_app::local_tz(), utc)
}

fn today(now: i64) -> String {
    crate::dsc::time::local_date(now, local_offset(now))
}

impl AppState {
    /// The active VFO's type when it is a plugin's.
    pub fn plugin_active(&self) -> Option<&'static PluginType> {
        let v = self.radio.active();
        v.type_def()?;
        plugin::lookup(&v.vfo_type)
    }

    /// Whether a plugin's view is on screen (it then takes the F-keys).
    pub fn plugin_view_shown(&self) -> bool {
        self.vfo_view_visible
            && self
                .plugin_active()
                .is_some_and(|t| self.plugins.running.contains_key(t.type_id()))
    }

    /// The service of the active VFO's plugin type.
    pub fn plugin_svc(&self) -> Option<&PluginSvc> {
        self.plugins.running.get(self.plugin_active()?.type_id())
    }

    pub(crate) fn plugin_svc_mut(&mut self) -> Option<&mut PluginSvc> {
        let id = self.plugin_active()?.type_id();
        self.plugins.running.get_mut(id)
    }

    fn plugin_setup(&self, ty: &PluginType) -> HostSetup {
        let id = ty.type_id();
        let rec = PathBuf::from(crate::app::expand_home(self.rec_dir_of(id)));
        let config = self
            .plugins
            .config_dir
            .clone()
            .unwrap_or_else(|| PathBuf::from(crate::app::expand_home("~/.config/ShellSDR")));
        HostSetup {
            dirs: dirs_for(ty, &rec, &config),
            location: self.location,
        }
    }

    /// The clock records are stamped with: the recording's in playback.
    fn plugin_clock(&self, now: f64) -> f64 {
        self.dsc_file_time().map_or(now, |(at, _, _)| at)
    }

    /// Keep the services in step with the VFOs: start a type's while one of
    /// its VFOs is active or enabled, stop it when none is; with `tick`,
    /// the periodic work.
    pub fn sync_plugins(&mut self, now: i64, tick: bool) {
        let clock = self.plugin_clock(now as f64);
        for ty in plugin::types() {
            let id = ty.type_id();
            let wanted = self.type_vfo(id).is_some();
            if !wanted {
                if self.plugins.running.remove(id).is_some() {
                    self.plugins.status.retain(|(t, _), _| t != id);
                    self.plugins.plots.retain(|(t, _, _), _| t != id);
                }
                continue;
            }
            if ty.failure().is_some() {
                self.plugin_failed(ty);
                continue;
            }
            let setup = self.plugin_setup(ty);
            if !self.plugins.running.contains_key(id) {
                match PluginService::start(ty, setup.clone()) {
                    Ok(Some(svc)) => {
                        let book = Book::open(&setup.dirs.messages, &today(now), true);
                        self.plugins.running.insert(
                            id,
                            PluginSvc {
                                svc,
                                book,
                                ui: PluginUi::default(),
                                rung: None,
                                pictures: BTreeMap::new(),
                            },
                        );
                    }
                    Ok(None) => continue,
                    Err(_) => {
                        self.plugin_failed(ty);
                        continue;
                    }
                }
            }
            let Some(p) = self.plugins.running.get_mut(id) else {
                continue;
            };
            if p.svc.dirs() != setup.dirs {
                p.svc.set_setup(&setup);
                p.book = Book::open(&setup.dirs.messages, &today(now), true);
            } else {
                p.svc.set_setup(&setup);
            }
            p.svc.set_clock(clock);
            if tick {
                p.svc.tick();
                // midnight: today's book is a new day's
                let d = today(now);
                if p.book.is_today() && p.book.day() != d {
                    p.book = Book::open(&setup.dirs.messages, &d, true);
                }
            }
            p.svc.take_wake();
            self.plugin_carry_out(id);
        }
        // types no longer loaded or listed
        let known: Vec<&str> = plugin::types().iter().map(|t| t.type_id()).collect();
        self.plugins.running.retain(|id, _| known.contains(id));
    }

    /// Report a type's failure once: an event and a notice.
    fn plugin_failed(&mut self, ty: &'static PluginType) {
        let id = ty.type_id();
        if self.plugins.reported.contains(&id) {
            return;
        }
        self.plugins.reported.push(id);
        let why = ty.failure().unwrap_or("failed").to_string();
        self.plugins.running.remove(id);
        self.report_event(
            Level::Error,
            Category::Plugin,
            format!("{id}: plugin failed: {why}"),
            None,
        );
        self.show_notice(format!("plugin {id} failed: {why}"));
    }

    /// Do what the service asked through the host table.
    fn plugin_carry_out(&mut self, id: &'static str) {
        let Some(p) = self.plugins.running.get_mut(id) else {
            return;
        };
        let mut out: HostOut = p.svc.take_out();
        let posted = std::mem::take(&mut out.effects);
        if out.records > 0 {
            p.book.follow();
        }
        let finished = crate::plugin_tabs::apply_pictures(&mut p.pictures, out.pictures);
        let pic_dir = p.svc.dirs().pictures;
        let clock = p.svc.clock();
        let mut saved = Vec::new();
        for pid in finished {
            let Some(pic) = p.pictures.get_mut(&pid) else {
                continue;
            };
            let utc = clock.floor() as i64;
            let path = pic_dir.join(crate::plugin_tabs::picture_file_name(
                utc,
                local_offset(utc),
                &pid,
            ));
            match pic.save_png(&path) {
                Ok(()) => {
                    pic.saved = Some(path.clone());
                    saved.push((pic.title.clone(), Ok(path)));
                }
                Err(e) => saved.push((pic.title.clone(), Err(e))),
            }
        }
        let failed = p.svc.failure().is_some();
        let banner = p
            .svc
            .last_view()
            .and_then(|v| v.banner.as_ref())
            .filter(|b| b.level == BannerLevel::Alert)
            .map(|b| b.text.clone());
        let ring = banner.is_some() && banner != p.rung;
        p.rung = banner;
        if out.bell || ring {
            self.plugins.bell = true;
        }
        let lower = id.to_lowercase();
        for (level, text) in out.events {
            let level = match level {
                1 => Level::Error,
                2 => Level::Warning,
                _ => Level::Info,
            };
            self.report_event(level, Category::Plugin, format!("{id}: {text}"), None);
        }
        if out.records > 0 {
            self.report_output(&format!("plugin.{lower}.records"), out.records as u64);
        }
        for (title, r) in saved {
            match r {
                Ok(path) => {
                    let file = path.display().to_string();
                    self.report_event(
                        Level::Info,
                        Category::Plugin,
                        format!("{id}: picture {title} saved"),
                        Some(file.clone()),
                    );
                    self.report_output(&format!("plugin.{lower}.pictures"), 1);
                    self.plugin_notice_for(id, format!("saved {file}"));
                }
                Err(e) => {
                    log::warn!("plugin {id}: {e}");
                    self.plugin_notice_for(id, e);
                }
            }
        }
        for (counter, n) in out.counts {
            if n > 0 {
                self.report_output(&format!("plugin.{lower}.{counter}"), n as u64);
            }
        }
        for (title, body, urgent) in out.notify {
            if let Err(e) = crate::dsc::notify::desktop(&title, &body, urgent) {
                log::debug!("plugin {id}: notify: {e}");
            }
        }
        if let Some(e) = out.errors.into_iter().next_back() {
            log::warn!("plugin {id}: {e}");
            self.plugin_notice_for(id, e);
        }
        if failed && let Some(ty) = plugin::lookup(id) {
            self.plugin_failed(ty);
            return;
        }
        // effects posted outside a command (ABI 1.1): a tune only while one
        // of the type's VFOs is the active one, never another type's VFO
        if !posted.is_empty()
            && let Some(ty) = plugin::lookup(id)
        {
            let mine = self.radio.active().vfo_type == id;
            for e in posted {
                if matches!(e, Effect::Tune { .. }) && !mine {
                    continue;
                }
                self.plugin_effect(ty, e);
            }
        }
    }

    /// Whether to ring the bell (the plugin asked, or a new alert banner).
    pub fn plugin_take_bell(&mut self) -> bool {
        std::mem::take(&mut self.plugins.bell)
    }

    /// Frames from the engine, for the VFO now active
    /// (`receive_vfo_data` makes the sending VFO the active one).
    pub fn plugin_receive(&mut self, items: Vec<DataItem>, now: f64) {
        if items.is_empty() {
            return;
        }
        let v = self.radio.active();
        let vfo = VfoInfo {
            index: self.radio.active_index(),
            name: v.name.clone(),
            hz: v.frequency_hz as f64,
        };
        let clock = self.plugin_clock(now);
        let mut touched = Vec::new();
        for item in items {
            let DataItem::PluginFrame {
                plugin,
                kind,
                id,
                data,
                t,
            } = item
            else {
                continue;
            };
            let Some(ty) = plugin::lookup(&plugin) else {
                continue;
            };
            let tid = ty.type_id();
            if !self.plugins.running.contains_key(tid) {
                self.sync_plugins(now as i64, false);
            }
            if kind == shellsdr_plugin::ffi::SSDR_FRAME_STATUS {
                self.plugins
                    .status
                    .insert((tid.to_string(), vfo.name.clone()), data.clone());
            }
            if kind == shellsdr_plugin::ffi::SSDR_FRAME_PLOT {
                // ShellSDR's to draw, not the service's
                self.plugins
                    .plots
                    .entry((tid.to_string(), vfo.name.clone(), id))
                    .or_default()
                    .push(crate::plugin_tabs::plot_row(&data));
                continue;
            }
            let Some(p) = self.plugins.running.get_mut(tid) else {
                continue;
            };
            p.svc.set_clock(clock);
            p.svc.input(&vfo, kind, &id, &data, t);
            if !touched.contains(&tid) {
                touched.push(tid);
            }
        }
        for id in touched {
            self.plugin_carry_out(id);
        }
    }

    // ── The view ─────────────────────────────────────────────────────────

    /// The view's tab shown: the user's choice, else the plugin's.
    pub fn plugin_tab(&self) -> Option<String> {
        let p = self.plugin_svc()?;
        let view = p.svc.last_view()?;
        let ok = |id: &str| view.tabs.iter().any(|t| t.id == id);
        p.ui.tab
            .clone()
            .filter(|t| ok(t))
            .or_else(|| Some(view.tab.clone()).filter(|t| ok(t)))
            .or_else(|| view.tabs.first().map(|t| t.id.clone()))
    }

    /// Whether the tab shown is a records tab.
    pub fn plugin_on_records(&self) -> bool {
        let Some(p) = self.plugin_svc() else {
            return false;
        };
        let Some(view) = p.svc.last_view() else {
            return false;
        };
        let tab = self.plugin_tab();
        view.tabs
            .iter()
            .find(|t| Some(&t.id) == tab.as_ref())
            .is_some_and(|t| t.kind == TabKind::Records)
    }

    /// The records layout of the active plugin type.
    pub fn plugin_layout(&self) -> Option<&'static RecordLayout> {
        self.plugin_active()?.describe.records.as_ref()
    }

    /// The rows of the records list: indices into the book, after the
    /// search and the filter.
    pub fn plugin_rows(&self) -> Vec<usize> {
        let Some(p) = self.plugin_svc() else {
            return Vec::new();
        };
        let q = p.ui.query.to_lowercase();
        p.book
            .records
            .iter()
            .enumerate()
            .filter(|(_, r)| match &p.ui.filter {
                Some((f, v)) => field_text(r, f, 0) == *v,
                None => true,
            })
            .filter(|(_, r)| q.is_empty() || r.to_string().to_lowercase().contains(&q))
            .map(|(i, _)| i)
            .collect()
    }

    /// The selected record (the newest when following).
    pub fn plugin_selected(&self) -> Option<&Value> {
        let p = self.plugin_svc()?;
        let rows = self.plugin_rows();
        let i = match p.ui.sel {
            Some(s) => *rows.get(s)?,
            None => *rows.last()?,
        };
        p.book.records.get(i)
    }

    /// The F9 menus: the plugin's, then ShellSDR's Filter menu when the
    /// type declares fields to filter on.
    pub fn plugin_menus(&self) -> Vec<Menu> {
        let Some(p) = self.plugin_svc() else {
            return Vec::new();
        };
        let mut menus = p
            .svc
            .last_view()
            .map(|v| v.menus.clone())
            .unwrap_or_default();
        if let Some(l) = self.plugin_layout()
            && !l.filters.is_empty()
        {
            let mut items = vec![MenuItem::new("All", "", "clear").toggle(p.ui.filter.is_none())];
            for f in &l.filters {
                let mut seen: Vec<String> = Vec::new();
                for r in p.book.records.iter().rev() {
                    let v = field_text(r, f, 0);
                    if !v.is_empty() && !seen.contains(&v) {
                        seen.push(v);
                        if seen.len() == FILTER_VALUES {
                            break;
                        }
                    }
                }
                seen.sort();
                for v in seen {
                    let on = p.ui.filter.as_ref() == Some(&(f.clone(), v.clone()));
                    items.push(
                        MenuItem::new(format!("{f}: {v}"), "", format!("filter:{f}={v}"))
                            .toggle(on),
                    );
                }
            }
            menus.push(Menu {
                title: "Filter".into(),
                items,
            });
        }
        menus
    }

    /// The F-key bar: the plugin's, else ShellSDR's.
    pub fn plugin_fkeys(&self) -> Vec<(u8, String, String)> {
        let given = self
            .plugin_svc()
            .and_then(|p| p.svc.last_view())
            .map(|v| v.fkeys.clone())
            .unwrap_or_default();
        if given.is_empty() {
            FKEYS
                .iter()
                .map(|(k, l, c)| (*k, l.to_string(), c.to_string()))
                .collect()
        } else {
            given
        }
    }

    /// The view as the plugin last gave it.
    pub fn plugin_view(&self) -> Option<&View> {
        self.plugin_svc()?.svc.last_view()
    }

    pub fn plugin_notice(&mut self, text: String) {
        let until = self.now_secs + NOTICE_SECS;
        if let Some(p) = self.plugin_svc_mut() {
            p.ui.notice = Some((text, until));
        }
    }

    fn plugin_notice_for(&mut self, id: &str, text: String) {
        let until = self.now_secs + NOTICE_SECS;
        if let Some(p) = self.plugins.running.get_mut(id) {
            p.ui.notice = Some((text, until));
        }
    }

    /// Before drawing: ask the plugin for its view, keep the selected row
    /// inside the list window and the detail scroll in range.
    pub fn reconcile_plugin(&mut self, rows: usize, detail_rows: usize, detail_lines: usize) {
        use crate::plugin_tabs::Shown;
        let shown = self.plugin_shown();
        let n = match &shown {
            Shown::Table(_, r) => r.total,
            Shown::Text(l) => l.len(),
            _ => self.plugin_rows().len(),
        };
        let tab = self.plugin_tab().unwrap_or_default();
        let now = self.now_secs;
        let Some(PluginSvc { svc, ui, .. }) = self.plugin_svc_mut() else {
            return;
        };
        if ui.notice.as_ref().is_some_and(|(_, until)| *until <= now) {
            ui.notice = None;
        }
        ui.list_rows = rows;
        ui.detail_rows = detail_rows;
        ui.detail_scroll = ui
            .detail_scroll
            .min(detail_lines.saturating_sub(detail_rows));
        match &shown {
            Shown::Table(..) => {
                ui.row_sel = ui.row_sel.min(n.saturating_sub(1));
                if rows > 0 {
                    if ui.row_sel < ui.list_top {
                        ui.list_top = ui.row_sel;
                    } else if ui.row_sel >= ui.list_top + rows {
                        ui.list_top = ui.row_sel + 1 - rows;
                    }
                }
                ui.list_top = ui.list_top.min(n.saturating_sub(rows));
            }
            Shown::Text(_) => {
                let last = n.saturating_sub(rows.max(1));
                ui.text_top = ui.text_top.filter(|t| *t < last);
            }
            _ => {
                if let Some(s) = ui.sel {
                    ui.sel = (n > 0).then(|| s.min(n - 1));
                }
                let sel = ui.sel.unwrap_or(n.saturating_sub(1));
                if rows > 0 {
                    if sel < ui.list_top {
                        ui.list_top = sel;
                    } else if sel >= ui.list_top + rows {
                        ui.list_top = sel + 1 - rows;
                    }
                    ui.list_top = ui.list_top.min(n.saturating_sub(rows));
                    if ui.sel.is_none() {
                        ui.list_top = n.saturating_sub(rows);
                    }
                }
            }
        }
        let view = svc.view(&Viewport {
            tab: tab.clone(),
            first: ui.list_top,
            count: rows,
        });
        // a table's cursor stays on its row's key while rows come and go
        if let Some(Rows { first, items, .. }) = view.and_then(|v| {
            v.tabs
                .iter()
                .find(|t| t.id == tab)
                .and_then(|t| match &t.kind {
                    TabKind::Table { rows, .. } => Some(rows),
                    _ => None,
                })
        }) {
            match &ui.row_key {
                Some(k) => {
                    if let Some(j) = items.iter().position(|r| r.key == *k) {
                        ui.row_sel = first + j;
                    }
                }
                None => {
                    ui.row_key = ui
                        .row_sel
                        .checked_sub(*first)
                        .and_then(|j| items.get(j))
                        .map(|r| r.key.clone());
                }
            }
        }
    }

    // ── Keys, clicks, commands ───────────────────────────────────────────

    fn plugin_prompt(&mut self, target: PromptTarget, title: &str, value: String) {
        self.prompt = Some(crate::ui::prompt::TextPrompt::new(title, value));
        self.prompt_target = Some(target);
    }

    /// A function key (only for a plugin's view).
    pub fn plugin_fkey(&mut self, n: u8) {
        if !self.plugin_view_shown() {
            return;
        }
        if let Some((_, _, cmd)) = self.plugin_fkeys().into_iter().find(|(k, _, _)| *k == n) {
            self.plugin_command(&cmd);
        }
    }

    /// Carry out a command: ShellSDR's own, else the plugin's.
    pub fn plugin_command(&mut self, cmd: &str) {
        let Some(ty) = self.plugin_active() else {
            return;
        };
        let now = self.now_secs as i64;
        let tabs: Vec<String> = self
            .plugin_view()
            .map(|v| v.tabs.iter().map(|t| t.id.clone()).collect())
            .unwrap_or_default();
        let tab = self.plugin_tab();
        let record = self.plugin_selected().cloned();
        let row = self.plugin_row_key();
        let Some(p) = self.plugin_svc_mut() else {
            return;
        };
        p.ui.menu = None;
        match cmd {
            "help" => self.toggle_help(),
            "menu" => {
                if !self.plugin_menus().is_empty()
                    && let Some(p) = self.plugin_svc_mut()
                {
                    p.ui.menu = Some((0, 0));
                }
            }
            "next_tab" => {
                if !tabs.is_empty() {
                    let i = tab
                        .and_then(|t| tabs.iter().position(|x| *x == t))
                        .map_or(0, |i| (i + 1) % tabs.len());
                    p.ui.tab = Some(tabs[i].clone());
                    p.ui.list_top = 0;
                }
            }
            "detail" => {
                p.ui.detail_open = !p.ui.detail_open;
                if !p.ui.detail_open {
                    p.ui.part = crate::plugin_app::PluginPart::List;
                }
            }
            "follow" => {
                p.ui.sel = None;
                self.plugin_notice("following the newest".into());
            }
            "search" => {
                let q = p.ui.query.clone();
                self.plugin_prompt(PromptTarget::PluginSearch, "Search the records", q);
            }
            "clear" => {
                p.ui.query.clear();
                p.ui.filter = None;
            }
            "day" => {
                let d = p.book.day().to_string();
                self.plugin_prompt(PromptTarget::PluginDay, "Show the day (YYYY-MM-DD)", d);
            }
            "today" => {
                let dir = p.book.dir().to_path_buf();
                p.book = Book::open(&dir, &today(now), true);
                p.ui.sel = None;
            }
            "copy" => match record {
                Some(r) => {
                    let text = r.to_string();
                    let msg = match crate::hfdl::service::copy_to_clipboard(&text) {
                        Ok(how) => format!("copied ({how})"),
                        Err(e) => e,
                    };
                    self.plugin_notice(msg);
                }
                None => self.plugin_notice("no record selected".into()),
            },
            c if c.starts_with("tab:") => {
                let t = c["tab:".len()..].to_string();
                if tabs.contains(&t) {
                    p.ui.tab = Some(t);
                    p.ui.list_top = 0;
                }
            }
            c if c.starts_with("filter:") => {
                if let Some((f, v)) = c["filter:".len()..].split_once('=') {
                    p.ui.filter = Some((f.to_string(), v.to_string()));
                    p.ui.sel = None;
                }
            }
            _ => {
                let c = Command {
                    cmd: cmd.to_string(),
                    tab: tab.unwrap_or_default(),
                    row,
                    record,
                    text: None,
                    ..Default::default()
                };
                self.plugin_send(ty, c);
            }
        }
    }

    /// A command to the plugin and its effects.
    pub(crate) fn plugin_send(&mut self, ty: &'static PluginType, c: Command) -> usize {
        let id = ty.type_id();
        let Some(p) = self.plugins.running.get_mut(id) else {
            return 0;
        };
        let effects = p.svc.command(&c);
        let n = effects.len();
        self.plugin_carry_out(id);
        for e in effects {
            self.plugin_effect(ty, e);
        }
        n
    }

    fn plugin_effect(&mut self, ty: &'static PluginType, e: Effect) {
        match e {
            Effect::Notice { text } => self.plugin_notice(text),
            Effect::Redraw => {}
            Effect::Copy { text } => {
                let msg = match crate::hfdl::service::copy_to_clipboard(&text) {
                    Ok(how) => format!("copied ({how})"),
                    Err(e) => e,
                };
                self.plugin_notice(msg);
            }
            Effect::Prompt { title, cmd, value } => {
                if let Some(p) = self.plugins.running.get_mut(ty.type_id()) {
                    p.ui.pending = Some(cmd);
                }
                self.plugin_prompt(PromptTarget::PluginEffect, &title, value);
            }
            Effect::Tune { hz, settings } => {
                if !(hz.is_finite() && hz > 0.0) {
                    self.plugin_notice(format!("cannot tune to {hz} Hz"));
                    return;
                }
                if let Some(Value::Object(o)) = settings
                    && self.radio.active().vfo_type == ty.type_id()
                {
                    let mut s = self.radio.active().type_settings();
                    for (k, v) in o {
                        s.insert(k, v);
                    }
                    self.radio.set_active_type_settings(&s);
                }
                self.tune_active_to(hz.round() as u64);
                self.plugin_notice(format!("tuned to {:.1} kHz", hz / 1000.0));
            }
        }
    }

    pub(crate) fn plugin_prompt_confirm(
        &mut self,
        target: PromptTarget,
        text: &str,
    ) -> Result<(), String> {
        let ty = self.plugin_active().ok_or("not a plugin's VFO")?;
        let tab = self.plugin_tab();
        let record = self.plugin_selected().cloned();
        let row = self.plugin_row_key();
        let p = self.plugin_svc_mut().ok_or("the plugin has no service")?;
        let t = text.trim();
        match target {
            PromptTarget::PluginSearch => {
                p.ui.query = t.to_string();
                p.ui.sel = None;
            }
            PromptTarget::PluginDay => {
                if crate::dsc::time::parse_iso_utc(&format!("{t}T00:00:00Z")).is_none() {
                    return Err("a date as YYYY-MM-DD".into());
                }
                let dir = p.book.dir().to_path_buf();
                let now = self.now_secs as i64;
                let is_today = t == today(now);
                let p = self.plugin_svc_mut().ok_or("the plugin has no service")?;
                p.book = Book::open(&dir, t, is_today);
                p.ui.sel = None;
                let n = p.book.records.len();
                self.plugin_notice(format!("{t}: {n} records"));
            }
            PromptTarget::PluginEffect => {
                let cmd = p.ui.pending.take().ok_or("no command waits")?;
                let c = Command {
                    cmd,
                    tab: tab.unwrap_or_default(),
                    row,
                    record,
                    text: Some(text.to_string()),
                    ..Default::default()
                };
                self.plugin_send(ty, c);
            }
            _ => {}
        }
        Ok(())
    }

    /// A key in the F9 menu bar.
    pub fn plugin_menu_key(&mut self, action: crate::ui::run::Action) -> bool {
        use crate::ui::run::Action;
        let Some((top, item)) = self.plugin_svc().and_then(|p| p.ui.menu) else {
            return false;
        };
        let menus = self.plugin_menus();
        let n = menus.len().max(1);
        let top = top.min(n - 1);
        let items = menus.get(top).map_or(1, |m| m.items.len().max(1));
        let set = |s: &mut Self, m| {
            if let Some(p) = s.plugin_svc_mut() {
                p.ui.menu = m;
            }
        };
        match action {
            Action::Left => set(self, Some(((top + n - 1) % n, 0))),
            Action::Right => set(self, Some(((top + 1) % n, 0))),
            Action::Up => set(self, Some((top, (item + items - 1) % items))),
            Action::Down => set(self, Some((top, (item + 1) % items))),
            Action::Enter => {
                if let Some(cmd) = menus
                    .get(top)
                    .and_then(|m| m.items.get(item))
                    .map(|i| i.cmd.clone())
                {
                    self.plugin_command(&cmd);
                }
                set(self, None);
            }
            Action::Escape | Action::FKey(9) => set(self, None),
            Action::Quit => {
                set(self, None);
                self.request_quit();
            }
            _ => {}
        }
        true
    }

    /// Whether the plugin's menu bar is open.
    pub fn plugin_menu_open(&self) -> bool {
        self.plugin_svc().is_some_and(|p| p.ui.menu.is_some())
    }

    /// A menu item clicked.
    pub fn plugin_menu_item(&mut self, top: usize, item: usize) {
        let cmd = self
            .plugin_menus()
            .get(top)
            .and_then(|m| m.items.get(item))
            .map(|i| i.cmd.clone());
        if let Some(p) = self.plugin_svc_mut() {
            p.ui.menu = None;
        }
        if let Some(cmd) = cmd {
            self.plugin_command(&cmd);
        }
    }

    pub fn plugin_menu_title(&mut self, top: usize) {
        if let Some(p) = self.plugin_svc_mut() {
            p.ui.menu = Some((top, 0));
        }
    }

    pub fn plugin_close_menu(&mut self) {
        if let Some(p) = self.plugin_svc_mut() {
            p.ui.menu = None;
        }
    }

    /// A key on the view; false when the view does not take it.
    pub fn plugin_key(&mut self, action: crate::ui::run::Action) -> bool {
        use crate::ui::nav::NavKey;
        use crate::ui::run::Action;
        let Some(ty) = self.plugin_active() else {
            return false;
        };
        if let Action::Char(c) = action {
            let mine = self.plugin_view().and_then(|v| {
                v.letters
                    .iter()
                    .find(|(l, _)| l.chars().eq(std::iter::once(c)))
                    .map(|(_, cmd)| cmd.clone())
            });
            let cmd = mine.or_else(|| match c {
                '/' => Some("search".into()),
                'f' => Some("follow".into()),
                _ => None,
            });
            return match cmd {
                Some(cmd) => {
                    self.plugin_command(&cmd);
                    true
                }
                None => false,
            };
        }
        let shown = self.plugin_shown();
        let n = match &shown {
            crate::plugin_tabs::Shown::Table(_, r) => r.total,
            crate::plugin_tabs::Shown::Text(l) => l.len(),
            _ => self.plugin_rows().len(),
        };
        let Some(p) = self.plugin_svc_mut() else {
            return false;
        };
        let ui = &mut p.ui;
        let page = ui.list_rows.max(1) as isize;
        let dpage = ui.detail_rows.max(1);
        let delta = match action {
            Action::Up => Some(-1),
            Action::Down => Some(1),
            Action::PageUp => Some(-page),
            Action::PageDown => Some(page),
            Action::Home => Some(isize::MIN / 2),
            Action::End => Some(isize::MAX / 2),
            _ => None,
        };
        match (ui.part, action) {
            (PluginPart::List, Action::Nav(NavKey::Tab)) if ui.detail_open => {
                ui.part = PluginPart::Detail
            }
            (PluginPart::Detail, Action::Nav(NavKey::BackTab)) => ui.part = PluginPart::List,
            (PluginPart::Detail, Action::Nav(NavKey::Tab)) => {
                ui.part = PluginPart::List;
                return false;
            }
            (_, Action::Nav(_)) => return false,
            (PluginPart::List, _) if delta.is_some() => {
                use crate::plugin_tabs::Shown;
                let d = delta.unwrap_or(0);
                match &shown {
                    Shown::Table(..) if n > 0 => {
                        ui.row_sel = (ui.row_sel as isize)
                            .saturating_add(d)
                            .clamp(0, n as isize - 1) as usize;
                        ui.row_key = None;
                    }
                    Shown::Text(_) => {
                        let last = n.saturating_sub(ui.list_rows.max(1));
                        let cur = ui.text_top.unwrap_or(last) as isize;
                        let to = cur.saturating_add(d).clamp(0, last as isize) as usize;
                        // the tail follows again
                        ui.text_top = (to < last).then_some(to);
                    }
                    Shown::Records if n > 0 => {
                        let cur = ui.sel.unwrap_or(n - 1) as isize;
                        let to = cur.saturating_add(d).clamp(0, n as isize - 1) as usize;
                        // the last row with End follows again
                        ui.sel = (!(to == n - 1 && d > 0)).then_some(to);
                    }
                    Shown::Records | Shown::Table(..) => {}
                    _ => return false,
                }
                ui.detail_scroll = 0;
            }
            (PluginPart::Detail, Action::Up) => {
                ui.detail_scroll = ui.detail_scroll.saturating_sub(1)
            }
            (PluginPart::Detail, Action::Down) => ui.detail_scroll += 1,
            (PluginPart::Detail, Action::PageUp) => {
                ui.detail_scroll = ui.detail_scroll.saturating_sub(dpage)
            }
            (PluginPart::Detail, Action::PageDown) => ui.detail_scroll += dpage,
            (PluginPart::Detail, Action::Home) => ui.detail_scroll = 0,
            (PluginPart::Detail, Action::End) => ui.detail_scroll = usize::MAX / 2,
            (_, Action::Enter) => {
                let tab = self.plugin_tab().unwrap_or_default();
                let record = self.plugin_selected().cloned();
                let row = self.plugin_row_key();
                let c = Command {
                    cmd: "enter".into(),
                    tab,
                    row,
                    record,
                    text: None,
                    ..Default::default()
                };
                if self.plugin_send(ty, c) == 0 {
                    self.plugin_command("detail");
                }
            }
            (_, Action::Escape) => {
                if ui.marker_pick.take().is_some() {
                } else if !ui.query.is_empty() || ui.filter.is_some() {
                    ui.query.clear();
                    ui.filter = None;
                } else if ui.detail_open {
                    ui.detail_open = false;
                    ui.part = PluginPart::List;
                } else {
                    return false;
                }
            }
            (_, Action::Find) => self.plugin_command("search"),
            _ => return false,
        }
        true
    }

    /// A click on row `row` of the list: select; a second click opens the
    /// detail.
    pub fn plugin_click_row(&mut self, row: usize) {
        self.nav.focus = crate::ui::nav::Focus::WorkArea;
        let Some(p) = self.plugin_svc_mut() else {
            return;
        };
        p.ui.part = PluginPart::List;
        let table = matches!(self.plugin_shown(), crate::plugin_tabs::Shown::Table(..));
        if !table {
            let Some(p) = self.plugin_svc_mut() else {
                return;
            };
            let again = p.ui.sel == Some(row);
            p.ui.sel = Some(row);
            if again {
                self.plugin_command("detail");
            }
            return;
        }
        // a table's row: `select`, a second click `activate` (47.10)
        let Some(p) = self.plugin_svc_mut() else {
            return;
        };
        let again = p.ui.row_sel == row;
        p.ui.row_sel = row;
        p.ui.row_key = None;
        let key = self.plugin_row_key_at(row);
        let Some(ty) = self.plugin_active() else {
            return;
        };
        let c = Command {
            cmd: if again { "activate" } else { "select" }.into(),
            tab: self.plugin_tab().unwrap_or_default(),
            row: key,
            ..Default::default()
        };
        self.plugin_send(ty, c);
    }

    /// The key of table row `i`, when the model has it.
    fn plugin_row_key_at(&self, i: usize) -> Option<String> {
        let crate::plugin_tabs::Shown::Table(_, rows) = self.plugin_shown() else {
            return None;
        };
        rows.items
            .get(i.checked_sub(rows.first)?)
            .map(|r| r.key.clone())
    }

    /// A click on tab `i`.
    pub fn plugin_click_tab(&mut self, i: u8) {
        let id = self
            .plugin_view()
            .and_then(|v| v.tabs.get(usize::from(i)))
            .map(|t| t.id.clone());
        if let Some(id) = id {
            self.plugin_command(&format!("tab:{id}"));
        }
    }

    /// A click on the banner: the plugin's `ack`.
    pub fn plugin_click_banner(&mut self) {
        self.plugin_command("ack");
    }

    pub fn plugin_set_part(&mut self, part: PluginPart) {
        self.nav.focus = crate::ui::nav::Focus::WorkArea;
        if let Some(p) = self.plugin_svc_mut() {
            p.ui.part = part;
        }
    }

    pub fn plugin_scroll_detail(&mut self, up: bool, rows: usize) {
        if let Some(p) = self.plugin_svc_mut() {
            let d = &mut p.ui.detail_scroll;
            *d = if up {
                d.saturating_sub(rows)
            } else {
                *d + rows
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("plugin-app-tests")
            .join(name);
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_book_reads_its_day_and_follows_what_is_appended() {
        use std::io::Write;
        let dir = scratch("book");
        let path = dir.join("2026-12-10.ndjson");
        std::fs::write(&path, "{\"v\":1,\"a\":1}\nnot json\n{\"v\":1,\"a\":2}\n").unwrap();
        let mut b = Book::open(&dir, "2026-12-10", true);
        assert_eq!(b.records.len(), 2);
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        // half a line waits for its end
        write!(f, "{{\"v\":1,").unwrap();
        assert_eq!(b.follow(), 0);
        writeln!(f, "\"a\":3}}").unwrap();
        assert_eq!(b.follow(), 1);
        assert_eq!(b.records[2]["a"], 3);
        // a replaced (shorter) file is read again
        std::fs::write(&path, "{\"a\":9}\n").unwrap();
        b.follow();
        assert_eq!(b.records.len(), 1);
        assert_eq!(b.records[0]["a"], 9);
        // a day without a file is empty
        assert!(Book::open(&dir, "2026-12-09", false).records.is_empty());
    }

    #[test]
    fn field_text_shows_utc_as_local_time_and_values_plainly() {
        let r = serde_json::json!({"utc": "2026-12-10T12:00:05Z", "khz": 7030.5,
            "vfo": "A", "w": true});
        assert_eq!(field_text(&r, "utc", 3600), "13:00:05");
        assert_eq!(field_text(&r, "khz", 0), "7030.5");
        assert_eq!(field_text(&r, "vfo", 0), "A");
        assert_eq!(field_text(&r, "w", 0), "yes");
        assert_eq!(field_text(&r, "none", 0), "");
    }
}
