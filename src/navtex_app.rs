//! The NAVTEX VFO in the app (0.4.13, spec 34.6): the message service's
//! lifecycle, the text from the engine, and the Work Area view's commands
//! (function keys, the F9 menu, the focused view's keys, prompts). The view
//! itself is drawn by `ui::navtex_view`.

use crate::app::{AppState, PromptTarget};
use crate::navtex::service::{NavtexPrefs, NavtexService, Origin};
use crate::vfo::types::{DataItem, NAVTEX};

/// What a function key or menu item does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavtexCmd {
    Help,
    Save,
    Live,
    Copy,
    Detail,
    Search,
    Follow,
    Menu,
    PrevDay,
    NextDay,
    SafetyOnly,
    SarOnly,
    HideText,
    EveryCopy,
    ClearFilters,
    Location,
    Reverse,
    Bookmarks,
    Sound,
    Notify,
    Ack,
    About,
}

/// The function-key bar, left to right.
pub const FKEYS: [(u8, NavtexCmd); 8] = [
    (1, NavtexCmd::Help),
    (2, NavtexCmd::Save),
    (3, NavtexCmd::Live),
    (5, NavtexCmd::Copy),
    (6, NavtexCmd::Detail),
    (7, NavtexCmd::Search),
    (8, NavtexCmd::Follow),
    (9, NavtexCmd::Menu),
];

/// The label of a function key.
pub fn fkey_label(cmd: NavtexCmd) -> &'static str {
    match cmd {
        NavtexCmd::Help => "Help",
        NavtexCmd::Save => "Save",
        NavtexCmd::Live => "Live",
        NavtexCmd::Copy => "Copy",
        NavtexCmd::Detail => "Detail",
        NavtexCmd::Search => "Search",
        NavtexCmd::Follow => "Follow",
        NavtexCmd::Menu => "Menu",
        _ => "",
    }
}

/// One menu item: its label, its key hint, and its command.
pub struct MenuItem {
    pub label: &'static str,
    pub key: &'static str,
    pub cmd: NavtexCmd,
}

const fn item(label: &'static str, key: &'static str, cmd: NavtexCmd) -> MenuItem {
    MenuItem { label, key, cmd }
}

/// The F9 menu bar: titles and their items.
pub const MENUS: [(&str, &[MenuItem]); 4] = [
    (
        "View",
        &[
            item("Detail", "F6", NavtexCmd::Detail),
            item("Live text", "F3 v", NavtexCmd::Live),
            item("Follow / Hold", "F8 f", NavtexCmd::Follow),
            item("Previous day", "p", NavtexCmd::PrevDay),
            item("Next day", "n", NavtexCmd::NextDay),
        ],
    ),
    (
        "Filter",
        &[
            item("Search...", "F7 /", NavtexCmd::Search),
            item("Safety only (A B D L)", "s", NavtexCmd::SafetyOnly),
            item("Search and rescue only", "d", NavtexCmd::SarOnly),
            item("Hide free text", "x", NavtexCmd::HideText),
            item("Every copy", "e", NavtexCmd::EveryCopy),
            item("Clear filters", "Esc", NavtexCmd::ClearFilters),
        ],
    ),
    (
        "Tools",
        &[
            item("Set my location...", "", NavtexCmd::Location),
            item("Reverse tones", "r", NavtexCmd::Reverse),
            item("Add NAVTEX bookmarks", "", NavtexCmd::Bookmarks),
            item("Alert sound", "b", NavtexCmd::Sound),
            item("Desktop notifications", "", NavtexCmd::Notify),
            item("Acknowledge alert", "a", NavtexCmd::Ack),
        ],
    ),
    (
        "Help",
        &[
            item("Keys", "F1", NavtexCmd::Help),
            item("About", "", NavtexCmd::About),
        ],
    ),
];

/// Which part of the view the focused Work Area acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NavtexPart {
    #[default]
    List,
    Detail,
}

/// The NAVTEX view's own UI state.
#[derive(Debug, Clone, PartialEq)]
pub struct NavtexUi {
    pub part: NavtexPart,
    pub detail_open: bool,
    /// The live text box.
    pub live_open: bool,
    /// First list row shown, and rows the list showed last frame.
    pub list_top: usize,
    pub list_rows: usize,
    pub detail_scroll: usize,
    pub detail_rows: usize,
    /// The open F9 menu: (title, item).
    pub menu: Option<(usize, usize)>,
    /// The latest notice and when it goes away (Unix seconds).
    pub notice: Option<(String, u64)>,
}

impl Default for NavtexUi {
    fn default() -> Self {
        Self {
            part: NavtexPart::List,
            detail_open: false,
            live_open: true,
            list_top: 0,
            list_rows: 0,
            detail_scroll: 0,
            detail_rows: 0,
            menu: None,
            notice: None,
        }
    }
}

/// How long a notice stays (s).
const NOTICE_SECS: u64 = 6;

/// The source label of a VFO frequency: `NAVTEX 518.0 kHz`.
pub fn source_label(hz: u64) -> String {
    format!("NAVTEX {:.1} kHz", hz as f64 / 1000.0)
}

impl AppState {
    /// Whether the active VFO is a NAVTEX decoder.
    pub fn navtex_active(&self) -> bool {
        let v = self.radio.active();
        v.vfo_type == NAVTEX && v.type_def().is_some()
    }

    /// Whether the NAVTEX view is on screen (it then takes the F-keys).
    pub fn navtex_view_shown(&self) -> bool {
        self.navtex_active() && self.vfo_view_visible
    }

    /// Keep the service in step with the VFO: start it when the VFO becomes
    /// NAVTEX, stop it (closing what is open) when it stops being one,
    /// follow the message folder, the menus' settings and the location;
    /// with `tick`, the periodic work.
    pub fn sync_navtex(&mut self, now: i64, tick: bool) {
        // One service for every NAVTEX VFO (1.0.0): it lives while any is.
        let Some(settings) = self.type_vfo(NAVTEX).map(|v| v.type_settings()) else {
            if let Some(mut s) = self.navtex.take() {
                s.flush();
                self.report_navtex_counts(s.take_reported());
                self.navtex_ui.menu = None;
            }
            return;
        };
        let rec = std::path::PathBuf::from(crate::app::expand_home(self.rec_dir_of(NAVTEX)));
        let dir = crate::vfo::types::navtex::message_dir(&settings, &rec);
        let prefs = NavtexPrefs::from_settings(&settings);
        let loc = self.location;
        match &mut self.navtex {
            None => {
                self.navtex = Some(NavtexService::new(
                    dir,
                    crate::dsc_app::local_tz(),
                    prefs,
                    loc,
                    now,
                ));
            }
            Some(s) => {
                if s.dir() != dir {
                    s.set_dir(dir, now);
                }
                if s.prefs() != &prefs {
                    s.set_prefs(prefs);
                }
                if s.location() != loc {
                    s.set_location(loc);
                }
                if tick {
                    s.tick(now);
                }
            }
        }
        if let Some(n) = self.navtex.as_mut().and_then(|s| s.take_notice()) {
            self.navtex_notice(n);
        }
        if self
            .navtex_ui
            .notice
            .as_ref()
            .is_some_and(|(_, until)| (now.max(0) as u64) >= *until)
        {
            self.navtex_ui.notice = None;
        }
    }

    pub fn navtex_notice(&mut self, text: String) {
        self.navtex_ui.notice = Some((text, self.now_secs + NOTICE_SECS));
    }

    /// Whether to ring the bell (a new alert with the sound on).
    pub fn navtex_take_bell(&mut self) -> bool {
        self.navtex.as_mut().is_some_and(|s| s.take_effects().bell)
    }

    /// Text from the engine. `now` is the wall clock (UTC s); during file
    /// playback the time comes from the file.
    pub fn navtex_receive(&mut self, items: Vec<DataItem>, now: f64) {
        if items.is_empty() {
            return;
        }
        if self.navtex.is_none() {
            self.sync_navtex(now as i64, false);
        }
        let hz = self.radio.active().frequency_hz;
        // the VFO the text came from (`with_vfo` made it the active one)
        let vfo = self.radio.active().name.clone();
        let file = self.dsc_file_time();
        let Some(svc) = self.navtex.as_mut() else {
            return;
        };
        let at = file.as_ref().map_or(now, |(at, _, _)| *at);
        svc.set_clock(at);
        let origin = Origin {
            khz: hz as f64 / 1000.0,
            src: source_label(hz),
            file: file.as_ref().map(|(_, ts, n)| (n.clone(), *ts)),
        };
        for item in items {
            if let DataItem::NavtexText {
                text,
                age_s,
                afc_hz,
                sync,
            } = item
            {
                svc.set_status(sync, afc_hz);
                if !text.is_empty() {
                    svc.receive_from(&vfo, &text, at - age_s, origin.clone());
                }
            }
        }
    }

    /// Change the menus' settings: kept in the VFO's NAVTEX table and
    /// handed to the service.
    pub fn navtex_set_prefs(&mut self, prefs: NavtexPrefs) {
        let mut s = self.radio.active().type_settings();
        prefs.write_to(&mut s);
        self.radio.set_active_type_settings(&s);
        if let Some(svc) = self.navtex.as_mut() {
            svc.set_prefs(prefs);
        }
    }

    /// A function key (only for the NAVTEX view).
    pub fn navtex_fkey(&mut self, n: u8) {
        if !self.navtex_view_shown() {
            return;
        }
        if let Some((_, cmd)) = FKEYS.iter().find(|(k, _)| *k == n) {
            self.navtex_command(*cmd);
        }
    }

    fn navtex_prompt(&mut self, target: PromptTarget, title: &str, value: String) {
        self.prompt = Some(crate::ui::prompt::TextPrompt::new(title, value));
        self.prompt_target = Some(target);
    }

    /// Carry out a command of the view.
    pub fn navtex_command(&mut self, cmd: NavtexCmd) {
        self.navtex_ui.menu = None;
        let now = self.now_secs as i64;
        let Some(svc) = self.navtex.as_mut() else {
            return;
        };
        let mut prefs = svc.prefs().clone();
        match cmd {
            NavtexCmd::Help => self.toggle_help(),
            NavtexCmd::Save => match svc.default_save_path() {
                Some(p) => self.navtex_prompt(
                    PromptTarget::NavtexSave,
                    "Save message as",
                    p.display().to_string(),
                ),
                None => self.navtex_notice("no message selected".into()),
            },
            NavtexCmd::Live => self.navtex_ui.live_open = !self.navtex_ui.live_open,
            NavtexCmd::Copy => {
                let r = match svc.detail_text() {
                    None => "no message selected".to_string(),
                    Some(t) => match crate::dsc::service::copy_to_clipboard(&t) {
                        Ok(tool) => format!("copied ({tool})"),
                        Err(e) => e,
                    },
                };
                self.navtex_notice(r);
            }
            NavtexCmd::Detail => {
                let ui = &mut self.navtex_ui;
                ui.detail_open = !ui.detail_open;
                if !ui.detail_open {
                    ui.part = NavtexPart::List;
                }
                ui.detail_scroll = 0;
            }
            NavtexCmd::Search => {
                let q = svc.query().to_string();
                self.navtex_prompt(
                    PromptTarget::NavtexSearch,
                    "Search (words: text, id, station, subject, kHz...)",
                    q,
                );
            }
            NavtexCmd::Follow => {
                let on = !svc.follow();
                svc.set_follow(on);
            }
            NavtexCmd::Menu => self.navtex_ui.menu = Some((0, 0)),
            NavtexCmd::PrevDay => svc.step_day(-1, now),
            NavtexCmd::NextDay => svc.step_day(1, now),
            NavtexCmd::SafetyOnly => {
                prefs.safety_only = !prefs.safety_only;
                self.navtex_set_prefs(prefs);
            }
            NavtexCmd::SarOnly => {
                prefs.sar_only = !prefs.sar_only;
                self.navtex_set_prefs(prefs);
            }
            NavtexCmd::HideText => {
                prefs.hide_text = !prefs.hide_text;
                self.navtex_set_prefs(prefs);
            }
            NavtexCmd::EveryCopy => {
                prefs.every_copy = !prefs.every_copy;
                self.navtex_set_prefs(prefs);
            }
            NavtexCmd::ClearFilters => {
                svc.clear_filters();
                let p = svc.prefs().clone();
                self.navtex_set_prefs(p);
            }
            NavtexCmd::Location => {
                let loc = self
                    .location
                    .map(|(a, b)| format!("{a}, {b}"))
                    .unwrap_or_default();
                self.navtex_prompt(
                    PromptTarget::NavtexLocation,
                    "My location (lat, lon; empty clears)",
                    loc,
                );
            }
            NavtexCmd::Reverse => {
                let mut s = self.radio.active().type_settings();
                let on = !crate::vfo::types::navtex::reverse(&s);
                s.insert(crate::vfo::types::navtex::REVERSE.into(), on.into());
                self.radio.set_active_type_settings(&s);
                self.navtex_notice(format!("tones {}", if on { "reversed" } else { "normal" }));
            }
            NavtexCmd::Bookmarks => {
                let n = self.add_navtex_bookmarks();
                self.navtex_notice(if n == 0 {
                    format!("the list {BOOKMARK_LIST} has every NAVTEX channel")
                } else {
                    format!("{n} NAVTEX bookmarks added to the list {BOOKMARK_LIST}")
                });
            }
            NavtexCmd::Sound => {
                prefs.alert_sound = !prefs.alert_sound;
                self.navtex_set_prefs(prefs);
            }
            NavtexCmd::Notify => {
                prefs.notifications = !prefs.notifications;
                self.navtex_set_prefs(prefs);
            }
            NavtexCmd::Ack => svc.acknowledge_alert(),
            NavtexCmd::About => self.navtex_notice(about_text()),
        }
    }

    /// ENTER on a NAVTEX prompt: apply it, or say why not (the prompt stays).
    pub(crate) fn navtex_prompt_confirm(
        &mut self,
        target: PromptTarget,
        text: &str,
    ) -> Result<(), String> {
        let Some(svc) = self.navtex.as_mut() else {
            return Err("not a NAVTEX VFO".into());
        };
        let t = text.trim();
        match target {
            PromptTarget::NavtexSearch => svc.set_query(t),
            PromptTarget::NavtexLocation => {
                let loc = if t.is_empty() {
                    None
                } else {
                    Some(crate::dsc::geo::parse_location(t).ok_or_else(|| {
                        format!("not a location: \"{t}\" (two signed decimal degrees, e.g. 54.687 25.280)")
                    })?)
                };
                self.set_location(loc);
            }
            PromptTarget::NavtexSave => {
                let path = std::path::PathBuf::from(crate::app::expand_home(t));
                svc.save_selected(&path)?;
                self.navtex_notice(format!("saved to {}", path.display()));
            }
            _ => {}
        }
        Ok(())
    }

    /// The toggle state of a menu command (None: not a toggle).
    pub fn navtex_toggle_state(&self, cmd: NavtexCmd) -> Option<bool> {
        let svc = self.navtex.as_ref()?;
        let p = svc.prefs();
        match cmd {
            NavtexCmd::Detail => Some(self.navtex_ui.detail_open),
            NavtexCmd::Live => Some(self.navtex_ui.live_open),
            NavtexCmd::Follow => Some(svc.follow()),
            NavtexCmd::SafetyOnly => Some(p.safety_only),
            NavtexCmd::SarOnly => Some(p.sar_only),
            NavtexCmd::HideText => Some(p.hide_text),
            NavtexCmd::EveryCopy => Some(p.every_copy),
            NavtexCmd::Reverse => Some(crate::vfo::types::navtex::reverse(
                &self.radio.active().type_settings(),
            )),
            NavtexCmd::Sound => Some(p.alert_sound),
            NavtexCmd::Notify => Some(p.notifications),
            _ => None,
        }
    }

    /// Keys for the open F9 menu. Returns whether the menu took the key.
    pub fn navtex_menu_key(&mut self, action: crate::ui::run::Action) -> bool {
        use crate::ui::run::Action;
        let Some((top, item)) = self.navtex_ui.menu else {
            return false;
        };
        let n = MENUS.len();
        let items = MENUS[top].1.len();
        match action {
            Action::Left => self.navtex_ui.menu = Some(((top + n - 1) % n, 0)),
            Action::Right => self.navtex_ui.menu = Some(((top + 1) % n, 0)),
            Action::Up => self.navtex_ui.menu = Some((top, (item + items - 1) % items)),
            Action::Down => self.navtex_ui.menu = Some((top, (item + 1) % items)),
            Action::Enter => self.navtex_command(MENUS[top].1[item].cmd),
            Action::Escape | Action::FKey(9) => self.navtex_ui.menu = None,
            Action::Quit => {
                self.navtex_ui.menu = None;
                self.request_quit();
            }
            _ => {}
        }
        true
    }

    /// Keys for the focused NAVTEX view. Returns whether it took the key.
    pub fn navtex_key(&mut self, action: crate::ui::run::Action) -> bool {
        use crate::ui::nav::NavKey;
        use crate::ui::run::Action;
        let Some(svc) = self.navtex.as_mut() else {
            return false;
        };
        let ui = &mut self.navtex_ui;
        let page = ui.list_rows.max(1) as isize;
        let dpage = ui.detail_rows.max(1);
        match (ui.part, action) {
            (NavtexPart::List, Action::Nav(NavKey::Tab)) if ui.detail_open => {
                ui.part = NavtexPart::Detail
            }
            (NavtexPart::Detail, Action::Nav(NavKey::BackTab)) => ui.part = NavtexPart::List,
            (NavtexPart::Detail, Action::Nav(NavKey::Tab)) => {
                ui.part = NavtexPart::List;
                return false;
            }
            (_, Action::Nav(_)) => return false,
            (NavtexPart::List, Action::Up) => svc.move_by(-1),
            (NavtexPart::List, Action::Down) => svc.move_by(1),
            (NavtexPart::List, Action::PageUp) => svc.move_by(-page),
            (NavtexPart::List, Action::PageDown) => svc.move_by(page),
            (NavtexPart::List, Action::Home) => svc.first(),
            (NavtexPart::List, Action::End) => svc.last(),
            (NavtexPart::Detail, Action::Up) => {
                ui.detail_scroll = ui.detail_scroll.saturating_sub(1)
            }
            (NavtexPart::Detail, Action::Down) => ui.detail_scroll += 1,
            (NavtexPart::Detail, Action::PageUp) => {
                ui.detail_scroll = ui.detail_scroll.saturating_sub(dpage)
            }
            (NavtexPart::Detail, Action::PageDown) => ui.detail_scroll += dpage,
            (NavtexPart::Detail, Action::Home) => ui.detail_scroll = 0,
            (NavtexPart::Detail, Action::End) => ui.detail_scroll = usize::MAX / 2,
            (_, Action::Enter) => {
                self.navtex_command(NavtexCmd::Detail);
                return true;
            }
            (_, Action::Escape) => {
                self.navtex_command(NavtexCmd::ClearFilters);
                return true;
            }
            (_, Action::Find) => {
                self.navtex_command(NavtexCmd::Search);
                return true;
            }
            (_, Action::ToggleDbAuto) => svc.acknowledge_alert(),
            (_, Action::Char(c)) => {
                let Some(cmd) = navtex_letter(c) else {
                    return false;
                };
                self.navtex_command(cmd);
                return true;
            }
            _ => return false,
        }
        true
    }

    /// Before drawing: keep the selected row inside the list window and the
    /// detail scroll in range.
    pub fn reconcile_navtex(&mut self, rows: usize, detail_rows: usize, detail_lines: usize) {
        let ui = &mut self.navtex_ui;
        ui.list_rows = rows;
        ui.detail_rows = detail_rows;
        ui.detail_scroll = ui
            .detail_scroll
            .min(detail_lines.saturating_sub(detail_rows));
        let Some(svc) = &self.navtex else {
            return;
        };
        let n = svc.len();
        let sel = svc.selected_row().unwrap_or(n.saturating_sub(1));
        if rows == 0 {
            return;
        }
        if sel < ui.list_top {
            ui.list_top = sel;
        } else if sel >= ui.list_top + rows {
            ui.list_top = sel + 1 - rows;
        }
        ui.list_top = ui.list_top.min(n.saturating_sub(rows));
    }

    /// A click on list row `row`: select it; a second click opens the detail.
    pub fn navtex_click_row(&mut self, row: usize) {
        self.nav.focus = crate::ui::nav::Focus::WorkArea;
        self.navtex_ui.part = NavtexPart::List;
        let Some(s) = self.navtex.as_mut() else {
            return;
        };
        let again = s.selected_row() == Some(row);
        s.select_row(row);
        if again {
            self.navtex_command(NavtexCmd::Detail);
        }
    }
}

/// The bookmark list of the NAVTEX and SITOR-B channels.
pub const BOOKMARK_LIST: &str = "NAVTEX";

/// The channels of spec 34.1: (name, Hz, notes).
pub const CHANNELS: [(&str, u64, &str); 14] = [
    ("NAVTEX 518", 518_000, "International NAVTEX (English)"),
    (
        "NAVTEX 490",
        490_000,
        "National NAVTEX (national languages)",
    ),
    ("NAVTEX 424", 424_000, "National NAVTEX (Japan)"),
    ("NAVTEX 4209.5", 4_209_500, "HF NAVTEX"),
    (
        "MSI 4210",
        4_210_000,
        "HF maritime safety information (SITOR-B)",
    ),
    (
        "MSI 6314",
        6_314_000,
        "HF maritime safety information (SITOR-B)",
    ),
    (
        "MSI 8416.5",
        8_416_500,
        "HF maritime safety information (SITOR-B); L2C Buenos Aires",
    ),
    (
        "MSI 12579",
        12_579_000,
        "HF maritime safety information (SITOR-B); UAT Moscow",
    ),
    (
        "MSI 16806.5",
        16_806_500,
        "HF maritime safety information (SITOR-B)",
    ),
    (
        "MSI 19680.5",
        19_680_500,
        "HF maritime safety information (SITOR-B)",
    ),
    (
        "MSI 22376",
        22_376_000,
        "HF maritime safety information (SITOR-B)",
    ),
    (
        "MSI 26100.5",
        26_100_500,
        "HF maritime safety information (SITOR-B)",
    ),
    (
        "SVO Olympia 8424",
        8_424_000,
        "Olympia Radio SITOR-B: NW PRESS, NW WX; mornings about 06:00-07:30 UTC",
    ),
    (
        "SVO Olympia 12603.5",
        12_603_500,
        "Olympia Radio SITOR-B: NW PRESS, NW WX",
    ),
];

/// The bookmark of a channel: the VFO on the assigned frequency.
pub fn channel_bookmark(name: &str, hz: u64, notes: &str) -> crate::bookmarks::model::Bookmark {
    let mut settings = crate::vfo::types::Settings::new();
    settings.insert(crate::vfo::types::navtex::REVERSE.into(), false.into());
    crate::bookmarks::model::Bookmark {
        name: name.to_string(),
        frequency_hz: hz,
        vfo_type: NAVTEX.to_string(),
        settings,
        notes: notes.to_string(),
        ..Default::default()
    }
}

impl AppState {
    /// Add the NAVTEX channels' bookmarks to the list `NAVTEX` (made if
    /// missing); those already there by name are kept. Returns how many
    /// were added.
    pub fn add_navtex_bookmarks(&mut self) -> usize {
        let m = &mut self.bookmarks;
        let list = match m.store.list_index(BOOKMARK_LIST) {
            Some(i) => i,
            None => {
                if m.create_list(BOOKMARK_LIST).is_err() {
                    return 0;
                }
                m.store.lists.len() - 1
            }
        };
        let mut added = 0;
        for (name, hz, notes) in CHANNELS {
            if m.store.lists[list].bookmarks.iter().any(|b| b.name == name) {
                continue;
            }
            if m.save_bookmark(None, list, channel_bookmark(name, hz, notes))
                .is_ok()
            {
                added += 1;
            }
        }
        added
    }
}

/// The About text (credits).
pub fn about_text() -> String {
    format!(
        "ShellSDR {} NAVTEX / SITOR-B decoder. Demodulator after fldigi's NAVTEX modem (Rik van Riel AB1KW), as adapted by Franco Venturi IW2DHW; station table from fldigi; ideas from sdroxide. GPL v3 or later.",
        crate::version::VERSION
    )
}

/// The view's own letter keys. Only letters ShellSDR itself leaves as plain
/// characters reach the view (`l`, `w`, `m` and others are global keys), so
/// each one here must translate to `Action::Char` (see the test).
const NAVTEX_LETTERS: [(char, NavtexCmd); 10] = [
    ('f', NavtexCmd::Follow),
    ('v', NavtexCmd::Live),
    ('p', NavtexCmd::PrevDay),
    ('n', NavtexCmd::NextDay),
    ('s', NavtexCmd::SafetyOnly),
    ('d', NavtexCmd::SarOnly),
    ('x', NavtexCmd::HideText),
    ('e', NavtexCmd::EveryCopy),
    ('r', NavtexCmd::Reverse),
    ('b', NavtexCmd::Sound),
];

fn navtex_letter(c: char) -> Option<NavtexCmd> {
    NAVTEX_LETTERS
        .iter()
        .find(|(k, _)| *k == c)
        .map(|(_, cmd)| *cmd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::run::Action;

    const NOW: i64 = 1_795_600_689;

    struct Tmp(std::path::PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn navtex_state(name: &str) -> (AppState, Tmp) {
        let dir =
            std::env::temp_dir().join(format!("shellsdr-navtexapp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = AppState::default();
        s.radio.set_type(NAVTEX);
        let mut st = s.radio.active().type_settings();
        st.insert(
            "message_dir".into(),
            dir.to_string_lossy().into_owned().into(),
        );
        st.insert("notifications".into(), false.into());
        s.radio.set_active_type_settings(&st);
        s.radio.active_mut_freq(518_000);
        s.vfo_view_visible = true;
        s.now_secs = NOW as u64;
        s.sync_navtex(NOW, false);
        (s, Tmp(dir))
    }

    /// A synthetic broadcast through the VFO type's processor, the engine's
    /// data items and the app into the service: the message in view and in
    /// the day file, with its station.
    #[test]
    fn a_broadcast_decodes_end_to_end() {
        use crate::navtex::sitor::{encode_bits, synth_iq};
        use crate::vfo::types::VfoType;
        let (mut s, _t) = navtex_state("e2e");
        let rate = 48_000.0;
        let mut iq = vec![num_complex::Complex32::new(0.0, 0.0); 24_000];
        iq.extend(synth_iq(
            &encode_bits("ZCZC UA05\nTALLINN NAV WARNING 05\nWRECK IN POSITION\nNNNN\n"),
            rate,
            1_000.0,
            0.2,
        ));
        iq.extend(vec![num_complex::Complex32::new(0.0, 0.0); 48_000]);
        let st = s.radio.active().type_settings();
        let mut proc = crate::vfo::types::navtex::NavtexType.build_processor(&st, rate, 1_000.0);
        let mut fed = 0usize;
        for blk in iq.chunks(4800) {
            proc.process(blk);
            fed += blk.len();
            s.navtex_receive(proc.take_data(), NOW as f64 + fed as f64 / rate);
        }
        let svc = s.navtex.as_mut().unwrap();
        assert_eq!(svc.len(), 1, "{:?}", svc.live());
        let r = svc.row(0).unwrap().rec.clone();
        assert_eq!(r.id, "UA05");
        assert!(r.complete);
        assert_eq!(r.src, "NAVTEX 518.0 kHz");
        assert_eq!(r.st.as_ref().unwrap().name, "Tallinn");
        assert!((NOW..NOW + 20).contains(&r.utc), "{}", r.utc);
        svc.flush();
        let lines = std::fs::read_to_string(svc.day_file()).unwrap();
        assert_eq!(lines.lines().count(), 1);
    }

    #[test]
    fn navtex_letters_are_not_global_keys() {
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
        for (c, _) in NAVTEX_LETTERS {
            let a =
                crate::ui::run::translate_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
            assert!(
                matches!(a, Some(Action::Char(x)) if x == c),
                "'{c}' is taken: {a:?}"
            );
        }
        for (_, items) in MENUS {
            for it in items {
                for k in it.key.split(' ').filter(|k| k.chars().count() == 1) {
                    let c = k.chars().next().unwrap();
                    if c.is_ascii_lowercase() && c != 'a' {
                        assert_eq!(navtex_letter(c), Some(it.cmd), "menu key '{c}'");
                    }
                }
            }
        }
    }

    #[test]
    fn channel_bookmarks_are_added_once() {
        let (mut s, _t) = navtex_state("bookmarks");
        assert_eq!(s.add_navtex_bookmarks(), CHANNELS.len());
        assert_eq!(s.add_navtex_bookmarks(), 0);
        let i = s.bookmarks.store.list_index(BOOKMARK_LIST).unwrap();
        let b = &s.bookmarks.store.lists[i].bookmarks;
        let svo = b.iter().find(|b| b.name == "SVO Olympia 8424").unwrap();
        assert_eq!(svo.frequency_hz, 8_424_000);
        assert_eq!(svo.vfo_type, NAVTEX);
        for (_, hz, _) in CHANNELS {
            assert_eq!(hz % 100, 0, "{hz} on the 100 Hz snap");
        }
    }

    #[test]
    fn the_service_lives_while_the_vfo_is_navtex() {
        let (mut s, _t) = navtex_state("life");
        assert!(s.navtex.is_some());
        s.radio.set_type(crate::vfo::types::VOICE);
        s.sync_navtex(NOW, false);
        assert!(s.navtex.is_none());
    }

    #[test]
    fn menus_toggle_and_persist_in_the_vfo_table() {
        let (mut s, _t) = navtex_state("menu");
        assert_eq!(s.navtex_toggle_state(NavtexCmd::SafetyOnly), Some(false));
        s.navtex_fkey(9);
        assert_eq!(s.navtex_ui.menu, Some((0, 0)));
        s.navtex_menu_key(Action::Right);
        s.navtex_menu_key(Action::Down);
        s.navtex_menu_key(Action::Enter);
        assert_eq!(s.navtex_toggle_state(NavtexCmd::SafetyOnly), Some(true));
        assert_eq!(s.radio.active().type_settings()["filter_safety"], true);
        assert!(s.navtex_key(Action::Char('r')));
        assert_eq!(s.radio.active().type_settings()["reverse"], true);
        assert!(s.navtex_ui.live_open);
        s.navtex_fkey(3);
        assert!(!s.navtex_ui.live_open);
    }

    #[test]
    fn prompts_validate_and_persist() {
        let (mut s, _t) = navtex_state("prompts");
        assert!(
            s.navtex_prompt_confirm(PromptTarget::NavtexLocation, "north")
                .is_err()
        );
        s.navtex_prompt_confirm(PromptTarget::NavtexLocation, "54.687 25.28")
            .unwrap();
        assert_eq!(s.location, Some((54.687, 25.28)));
        s.sync_navtex(NOW, false);
        assert_eq!(s.navtex.as_ref().unwrap().location(), Some((54.687, 25.28)));
        s.navtex_prompt_confirm(PromptTarget::NavtexSearch, " gale ")
            .unwrap();
        assert_eq!(s.navtex.as_ref().unwrap().query(), "gale");
    }
}
