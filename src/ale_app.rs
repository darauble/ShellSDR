//! The ALE VFO in the app (0.6.0, spec 60.6, step 60.9-6): the message
//! service's lifecycle, the channels each ALE VFO decodes (written into its
//! settings for the processor), the calls from the engine, and the Work Area
//! view's commands (function keys, the F9 menu, the focused view's keys,
//! prompts). The view itself is drawn by `ui::ale_view`.

use crate::ale::rx::{self, Channel};
use crate::ale::service::{AlePrefs, AleService, Heard, Tab};
use crate::app::{AppState, PromptTarget};
use crate::dsc::record::TimeSource;
use crate::vfo::types::{ALE, DataItem};

/// What a function key or menu item does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AleCmd {
    Help,
    Save,
    NextView,
    Calls,
    Stations,
    Networks,
    Channels,
    Regulars,
    RegularsSort,
    RegularsShow,
    RegularsPeriod,
    Watch,
    Copy,
    Detail,
    Search,
    Follow,
    Menu,
    Soundings,
    NextKind,
    AmdOnly,
    WatchedOnly,
    ClearFilters,
    StationCalls,
    AddOwn,
    WatchList,
    ToggleNetwork,
    OwnChannel,
    Update,
    Location,
    Day,
    Today,
    Sound,
    Notify,
    Ack,
    About,
}

/// The function-key bar, left to right.
pub const FKEYS: [(u8, AleCmd); 9] = [
    (1, AleCmd::Help),
    (2, AleCmd::Save),
    (3, AleCmd::NextView),
    (4, AleCmd::Watch),
    (5, AleCmd::Copy),
    (6, AleCmd::Detail),
    (7, AleCmd::Search),
    (8, AleCmd::Follow),
    (9, AleCmd::Menu),
];

/// The label of a function key.
pub fn fkey_label(cmd: AleCmd) -> &'static str {
    match cmd {
        AleCmd::Help => "Help",
        AleCmd::Save => "Save",
        AleCmd::NextView => "View",
        AleCmd::Watch => "Watch",
        AleCmd::Copy => "Copy",
        AleCmd::Detail => "Detail",
        AleCmd::Search => "Search",
        AleCmd::Follow => "Follow",
        AleCmd::Menu => "Menu",
        _ => "",
    }
}

/// One menu item: its label, its key hint, and its command.
pub struct MenuItem {
    pub label: &'static str,
    pub key: &'static str,
    pub cmd: AleCmd,
}

const fn item(label: &'static str, key: &'static str, cmd: AleCmd) -> MenuItem {
    MenuItem { label, key, cmd }
}

/// The F9 menu bar: titles and their items.
pub const MENUS: [(&str, &[MenuItem]); 5] = [
    (
        "View",
        &[
            item("Calls", "", AleCmd::Calls),
            item("Stations", "", AleCmd::Stations),
            item("Networks", "", AleCmd::Networks),
            item("Channels", "", AleCmd::Channels),
            item("Regulars", "r", AleCmd::Regulars),
            item("Regulars: sort", "s", AleCmd::RegularsSort),
            item("Regulars: period", "p", AleCmd::RegularsPeriod),
            item("Next view", "F3", AleCmd::NextView),
            item("Detail", "F6", AleCmd::Detail),
            item("Follow / Hold", "F8 f", AleCmd::Follow),
            item("Another day...", "d", AleCmd::Day),
            item("Today", "t", AleCmd::Today),
        ],
    ),
    (
        "Filter",
        &[
            item("Search...", "F7 /", AleCmd::Search),
            item("Soundings shown", "o", AleCmd::Soundings),
            item("Kind: next", "k", AleCmd::NextKind),
            item("AMD only", "m", AleCmd::AmdOnly),
            item("Watched only", "w", AleCmd::WatchedOnly),
            item("Regulars: all/new/gone", "n", AleCmd::RegularsShow),
            item("Clear filters", "Esc", AleCmd::ClearFilters),
        ],
    ),
    (
        "Stations",
        &[
            item("Watch / unwatch selected", "F4", AleCmd::Watch),
            item("Calls of selected", "Enter", AleCmd::StationCalls),
            item("Add selected to my list...", "+", AleCmd::AddOwn),
            item("Watch list...", "", AleCmd::WatchList),
        ],
    ),
    (
        "Tools",
        &[
            item("Update the lists from the web", "u", AleCmd::Update),
            item("Network on / off", "Space", AleCmd::ToggleNetwork),
            item("Add my channel...", "", AleCmd::OwnChannel),
            item("Set my location...", "", AleCmd::Location),
            item("Alert sound", "b", AleCmd::Sound),
            item("Desktop notifications", "", AleCmd::Notify),
            item("Acknowledge alert", "a", AleCmd::Ack),
        ],
    ),
    (
        "Help",
        &[
            item("Keys", "F1", AleCmd::Help),
            item("About", "", AleCmd::About),
        ],
    ),
];

/// Which part of the view the focused Work Area acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AlePart {
    #[default]
    List,
    Detail,
}

/// The ALE view's own UI state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AleUi {
    pub part: AlePart,
    pub detail_open: bool,
    pub list_top: usize,
    pub list_rows: usize,
    pub detail_scroll: usize,
    pub detail_rows: usize,
    /// The open F9 menu: (title, item).
    pub menu: Option<(usize, usize)>,
    /// The latest notice and when it goes away (Unix seconds).
    pub notice: Option<(String, u64)>,
    /// The channels every ALE VFO decodes, as last handed to the service.
    pub chosen: Vec<(String, Channel)>,
    /// Channels inside the spans past the limit, as last said.
    pub over: usize,
    /// The address `+` adds to `own.json`, while its prompt is open.
    pub add_own: Option<String>,
}

/// How long a notice stays (s).
const NOTICE_SECS: u64 = 6;

impl AppState {
    /// Whether the active VFO is an ALE decoder.
    pub fn ale_active(&self) -> bool {
        let v = self.radio.active();
        v.vfo_type == ALE && v.type_def().is_some()
    }

    /// Whether the ALE view is on screen (it then takes the F-keys).
    pub fn ale_view_shown(&self) -> bool {
        self.ale_active() && self.vfo_view_visible
    }

    /// The messages folder of the ALE VFOs: the Messages setting, else the
    /// recordings folder of ALE when one is set, else `ale` in the
    /// recordings folder.
    fn ale_dir(&self, settings: &crate::vfo::types::Settings) -> std::path::PathBuf {
        let rec = std::path::PathBuf::from(crate::app::expand_home(self.rec_dir_of(ALE)));
        let default = if self.rec_dirs.contains_key(ALE) {
            rec
        } else {
            rec.join("ale")
        };
        crate::vfo::types::ale::message_dir(settings, &default)
    }

    /// Keep the service in step with the ALE VFOs: start it when one is,
    /// stop it when none is, follow the folder, the menus' settings and the
    /// location, and give each ALE VFO the channels inside its span; with
    /// `tick`, the periodic work.
    pub fn sync_ale(&mut self, now: i64, tick: bool) {
        let Some(settings) = self.type_vfo(ALE).map(|v| v.type_settings()) else {
            if let Some(mut s) = self.ale.take() {
                self.report_ale_counts(s.take_reported());
                self.ale_ui.menu = None;
                self.ale_ui.chosen.clear();
            }
            return;
        };
        let dir = self.ale_dir(&settings);
        let prefs = AlePrefs::from_settings(&settings);
        let loc = self.location;
        let playing = self.dsc_file_time().is_some();
        match &mut self.ale {
            None => {
                self.ale = Some(AleService::new(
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
                if !playing {
                    s.set_clock(now as f64);
                }
                if tick {
                    s.tick(now);
                }
            }
        }
        self.ale_choose_channels();
        if self.ale_view_shown()
            && let Some(s) = self.ale.as_mut()
            && s.tab == Tab::Regulars
        {
            s.tick_regulars(now);
        }
        if let Some(n) = self.ale.as_mut().and_then(AleService::take_notice) {
            self.ale_notice(n);
        }
        if self
            .ale_ui
            .notice
            .as_ref()
            .is_some_and(|(_, until)| (now.max(0) as u64) >= *until)
        {
            self.ale_ui.notice = None;
        }
    }

    /// The channels of each ALE VFO (the active one and the enabled ones):
    /// those of the networks switched on inside its span and the band,
    /// written into its settings when they change.
    fn ale_choose_channels(&mut self) {
        let Some(wanted) = self.ale.as_ref().map(AleService::wanted_channels) else {
            return;
        };
        let center = self.center_hz() as f64;
        let rate = self.display_span_hz();
        let a = self.radio.active_index();
        let mut chosen = Vec::new();
        let mut over = 0;
        let mut updates = Vec::new();
        for (i, v) in self.radio.vfos().iter().enumerate() {
            if v.vfo_type != ALE || !(i == a || v.enabled) {
                continue;
            }
            let st = v.type_settings();
            let (ch, total) = rx::pick(
                &wanted,
                v.frequency_hz as f64,
                crate::vfo::types::ale::span_khz(&st),
                center,
                rate,
            );
            over += total - ch.len();
            let text = rx::format_channels(&ch);
            if st
                .get(crate::vfo::types::ale::CHANNELS)
                .and_then(|x| x.as_str())
                != Some(&text)
            {
                updates.push((i, text));
            }
            chosen.extend(ch.into_iter().map(|c| (v.name.clone(), c)));
        }
        for (i, text) in updates {
            self.with_vfo(i, |s| {
                let mut st = s.radio.active().type_settings();
                st.insert(crate::vfo::types::ale::CHANNELS.into(), text.into());
                s.radio.set_active_type_settings(&st);
            });
        }
        if self.ale_ui.chosen != chosen {
            if let Some(s) = self.ale.as_mut() {
                s.set_channels(&chosen);
            }
            self.ale_ui.chosen = chosen;
        }
        if over != self.ale_ui.over {
            self.ale_ui.over = over;
            if over > 0 {
                let n = self.ale_ui.chosen.len();
                self.ale_notice(format!(
                    "{n} of {} channels: switch networks off or narrow the span",
                    n + over
                ));
            }
        }
    }

    pub fn ale_notice(&mut self, text: String) {
        self.ale_ui.notice = Some((text, self.now_secs + NOTICE_SECS));
    }

    /// Whether to ring the bell (a watched address heard with the sound on).
    pub fn ale_take_bell(&mut self) -> bool {
        self.ale.as_mut().is_some_and(AleService::take_bell)
    }

    /// Calls and channel states from the engine, for the VFO now active
    /// (`receive_vfo_data` makes the sending VFO the active one). `now` is
    /// the wall clock (UTC s); during file playback the time comes from the
    /// file.
    pub fn ale_receive(&mut self, items: Vec<DataItem>, now: f64) {
        if items.is_empty() {
            return;
        }
        if self.ale.is_none() {
            self.sync_ale(now as i64, false);
        }
        let vfo = self.radio.active().name.clone();
        let file = self.dsc_file_time();
        let Some(svc) = self.ale.as_mut() else {
            return;
        };
        let clock = file.as_ref().map_or(now, |(at, _, _)| *at);
        svc.set_clock(clock);
        let mut heard = Vec::new();
        for item in items {
            match item {
                DataItem::AleCall(c) => {
                    let (time_source, name) = match &file {
                        Some((_, ts, name)) => (*ts, Some(name.clone())),
                        None => (TimeSource::Wallclock, None),
                    };
                    heard.push(Heard {
                        utc: clock - c.age_s,
                        call: *c,
                        vfo: vfo.clone(),
                        time_source,
                        file: name,
                    });
                }
                DataItem::AleStatus { channels } => svc.set_status(&vfo, channels),
                _ => {}
            }
        }
        svc.accept(heard, now as i64);
    }

    /// Change the menus' settings: kept in the VFO's settings and handed to
    /// the service.
    pub fn ale_set_prefs(&mut self, prefs: AlePrefs) {
        let mut s = self.radio.active().type_settings();
        prefs.write_to(&mut s);
        self.radio.set_active_type_settings(&s);
        if let Some(svc) = self.ale.as_mut() {
            svc.set_prefs(prefs);
        }
    }

    /// A function key (only for the ALE view).
    pub fn ale_fkey(&mut self, n: u8) {
        if !self.ale_view_shown() {
            return;
        }
        if let Some((_, cmd)) = FKEYS.iter().find(|(k, _)| *k == n) {
            self.ale_command(*cmd);
        }
    }

    fn ale_prompt(&mut self, target: PromptTarget, title: &str, value: String) {
        self.prompt = Some(crate::ui::prompt::TextPrompt::new(title, value));
        self.prompt_target = Some(target);
    }

    /// The address the view has selected: the station row, the regular, or
    /// the selected call's caller.
    pub fn ale_selected_address(&self) -> Option<String> {
        let svc = self.ale.as_ref()?;
        match svc.tab {
            Tab::Stations => svc.stations().get(svc.st_sel).map(|s| s.address.clone()),
            Tab::Regulars => svc.regulars().selected().map(|g| g.id().to_string()),
            _ => svc
                .selected_entry()
                .map(|e| e.rec.from.clone())
                .filter(|a| !a.is_empty()),
        }
    }

    /// Carry out a command of the view.
    /// The VFO block's `Networks` row: the ALE view, its Networks tab, with
    /// the focus.
    pub fn open_ale_networks(&mut self) {
        self.ale_command(AleCmd::Networks);
        self.work_owner = crate::ui::page::WorkOwner::Vfo;
        self.select_work_tab(crate::config::WorkAreaTab::Vfo);
        self.set_work_slot_visible(true);
        self.nav.set_work_area(true);
        self.nav.focus = crate::ui::nav::Focus::WorkArea;
    }

    /// The networks switched on with a channel among the VFO's (`settings`'
    /// channels), in the order of their channels.
    pub fn ale_vfo_networks(&self, settings: &crate::vfo::types::Settings) -> Vec<String> {
        let Some(svc) = self.ale.as_ref() else {
            return Vec::new();
        };
        let mut v: Vec<String> = Vec::new();
        for c in crate::vfo::types::ale::channels(settings) {
            let n = svc.network_at(c.khz);
            if !n.is_empty() && !v.contains(&n) {
                v.push(n);
            }
        }
        v
    }

    pub fn ale_command(&mut self, cmd: AleCmd) {
        self.ale_ui.menu = None;
        let addr = self.ale_selected_address();
        let now = self.now_secs as i64;
        let Some(svc) = self.ale.as_mut() else {
            return;
        };
        let mut prefs = svc.prefs().clone();
        match cmd {
            AleCmd::Help => self.toggle_help(),
            AleCmd::Save => match svc.default_save_path() {
                Some(p) => self.ale_prompt(
                    PromptTarget::AleSave,
                    "Save call as",
                    p.display().to_string(),
                ),
                None => self.ale_notice("no call selected".into()),
            },
            AleCmd::NextView => {
                svc.tab = svc.tab.next();
                self.ale_ui.list_top = 0;
            }
            AleCmd::Calls => svc.tab = Tab::Calls,
            AleCmd::Stations => svc.tab = Tab::Stations,
            AleCmd::Networks => svc.tab = Tab::Networks,
            AleCmd::Channels => svc.tab = Tab::Channels,
            AleCmd::Regulars => {
                svc.tab = if svc.tab == Tab::Regulars {
                    Tab::Calls
                } else {
                    Tab::Regulars
                };
                self.ale_ui.detail_scroll = 0;
                if svc.tab == Tab::Regulars {
                    svc.tick_regulars(now);
                }
            }
            AleCmd::RegularsSort => svc.regulars_mut().next_sort(),
            AleCmd::RegularsShow => svc.regulars_mut().next_show(),
            AleCmd::RegularsPeriod => svc.next_regulars_period(now),
            AleCmd::Watch => match addr {
                None => self.ale_notice("no station selected".into()),
                Some(a) => {
                    let had = prefs.watched(&a);
                    if had {
                        prefs.watch.retain(|w| !w.eq_ignore_ascii_case(&a));
                    } else {
                        prefs.watch.push(a.clone());
                    }
                    self.ale_set_prefs(prefs);
                    self.ale_notice(format!(
                        "{a} {}",
                        if had { "no longer watched" } else { "watched" }
                    ));
                }
            },
            AleCmd::Copy => {
                let text = match svc.tab {
                    Tab::Regulars => regular_detail_fields(svc).map(|f| {
                        f.iter()
                            .map(|(l, v)| format!("{l}: {v}"))
                            .collect::<Vec<_>>()
                            .join("\n")
                    }),
                    _ => svc.detail_text(),
                };
                let r = match text {
                    None => "no call selected".to_string(),
                    Some(t) => match crate::hfdl::service::copy_to_clipboard(&t) {
                        Ok(tool) => format!("copied ({tool})"),
                        Err(e) => e,
                    },
                };
                self.ale_notice(r);
            }
            AleCmd::Detail => {
                let ui = &mut self.ale_ui;
                ui.detail_open = !ui.detail_open;
                if !ui.detail_open {
                    ui.part = AlePart::List;
                }
                ui.detail_scroll = 0;
                if !matches!(svc.tab, Tab::Calls | Tab::Regulars) {
                    svc.tab = Tab::Calls;
                }
            }
            AleCmd::Search if svc.tab == Tab::Regulars => {
                let q = svc.regulars().query().to_string();
                self.ale_prompt(PromptTarget::AleSearch, "Search the regulars (address, network, who)", q);
            }
            AleCmd::Search => {
                let q = svc.query().to_string();
                self.ale_prompt(
                    PromptTarget::AleSearch,
                    "Search (words: address, kind, kHz, network, who, text)",
                    q,
                );
            }
            AleCmd::Follow => {
                let on = !svc.follow();
                svc.set_follow(on);
            }
            AleCmd::Menu => self.ale_ui.menu = Some((0, 0)),
            AleCmd::Soundings => {
                prefs.soundings = !prefs.soundings;
                self.ale_set_prefs(prefs);
            }
            AleCmd::NextKind => svc.next_kind_filter(),
            AleCmd::AmdOnly => {
                let on = !svc.amd_only();
                svc.set_amd_only(on);
            }
            AleCmd::WatchedOnly => {
                let on = !svc.watched_only();
                svc.set_watched_only(on);
            }
            AleCmd::ClearFilters => {
                if svc.tab == Tab::Regulars {
                    svc.regulars_mut().clear_filters();
                } else {
                    svc.clear_filters();
                }
            }
            AleCmd::StationCalls => match addr {
                None => self.ale_notice("no station selected".into()),
                Some(a) => {
                    svc.set_query(&a);
                    svc.tab = Tab::Calls;
                }
            },
            AleCmd::AddOwn => match addr {
                None => self.ale_notice("no station selected".into()),
                Some(a) => {
                    let who = svc
                        .lists()
                        .stations(&a)
                        .first()
                        .map(|(_, s)| s.who.clone())
                        .unwrap_or_default();
                    self.ale_ui.add_own = Some(a.clone());
                    self.ale_prompt(
                        PromptTarget::AleAddOwn,
                        &format!("Name of {a} in my list (own.json)"),
                        who,
                    );
                }
            },
            AleCmd::WatchList => {
                let w = prefs.watch.join(" ");
                self.ale_prompt(PromptTarget::AleWatch, "Watch list (ALE addresses)", w);
            }
            AleCmd::ToggleNetwork => {
                let rows = svc.networks();
                match rows.get(svc.net_sel).filter(|n| n.name != "Unknown") {
                    None => self.ale_notice("select a network in the Networks view".into()),
                    Some(n) => {
                        let name = n.name.clone();
                        let p = svc.toggle_network(&name);
                        let on = !p.networks_off.contains(&name);
                        self.ale_set_prefs(p);
                        self.ale_notice(format!("{name} {}", if on { "on" } else { "off" }));
                    }
                }
            }
            AleCmd::OwnChannel => self.ale_prompt(
                PromptTarget::AleOwnChannel,
                "My channel: kHz (the dial), l for LSB, a label (e.g. 7102 or 4632l Taiwan)",
                String::new(),
            ),
            AleCmd::Update => {
                if svc.updating() {
                    self.ale_notice("the lists are being updated".into());
                } else {
                    svc.start_update(now);
                }
            }
            AleCmd::Location => {
                let loc = self
                    .location
                    .map(|(a, b)| format!("{a}, {b}"))
                    .unwrap_or_default();
                self.ale_prompt(
                    PromptTarget::AleLocation,
                    "My location (lat, lon; empty clears)",
                    loc,
                );
            }
            AleCmd::Day => {
                let d = svc.day().to_string();
                self.ale_prompt(PromptTarget::AleDay, "Show the day (YYYY-MM-DD)", d);
            }
            AleCmd::Today => svc.show_day(None, now),
            AleCmd::Sound => {
                prefs.alert_sound = !prefs.alert_sound;
                self.ale_set_prefs(prefs);
            }
            AleCmd::Notify => {
                prefs.notifications = !prefs.notifications;
                self.ale_set_prefs(prefs);
            }
            AleCmd::Ack => svc.acknowledge_alert(),
            AleCmd::About => self.ale_notice(
                "2G ALE (MIL-STD-188-141B): every listed channel in the span; lists from KiwiSDR, Utility World, HFLink".into(),
            ),
        }
    }

    /// ENTER on an ALE prompt: apply it, or say why not (the prompt stays).
    pub(crate) fn ale_prompt_confirm(
        &mut self,
        target: PromptTarget,
        text: &str,
    ) -> Result<(), String> {
        let now = self.now_secs as i64;
        let Some(svc) = self.ale.as_mut() else {
            return Err("not an ALE VFO".into());
        };
        let mut prefs = svc.prefs().clone();
        let t = text.trim();
        match target {
            PromptTarget::AleSearch if svc.tab == Tab::Regulars => svc.regulars_mut().set_query(t),
            PromptTarget::AleSearch => svc.set_query(t),
            PromptTarget::AleSave => {
                let path = std::path::PathBuf::from(crate::app::expand_home(t));
                svc.save_selected(&path)?;
                self.ale_notice(format!("saved to {}", path.display()));
            }
            PromptTarget::AleWatch => {
                prefs.watch = t
                    .split([',', ' '])
                    .map(str::trim)
                    .filter(|w| !w.is_empty())
                    .map(str::to_ascii_uppercase)
                    .collect();
                self.ale_set_prefs(prefs);
            }
            PromptTarget::AleAddOwn => {
                let a = self.ale_ui.add_own.take().ok_or("no station")?;
                svc.add_own(&a, t)?;
                self.ale_notice(format!("{a} added to own.json"));
            }
            PromptTarget::AleOwnChannel => {
                let (c, label) = parse_own_channel(t)?;
                svc.add_own_channel(c, &label)?;
                self.ale_notice(format!("{:.1} kHz added to own.json", c.khz));
            }
            PromptTarget::AleLocation => {
                let loc = if t.is_empty() {
                    None
                } else {
                    Some(crate::dsc::geo::parse_location(t).ok_or_else(|| {
                        format!("not a location: \"{t}\" (two signed decimal degrees, e.g. 54.687 25.280)")
                    })?)
                };
                self.set_location(loc);
                if let Some(s) = self.ale.as_mut() {
                    s.set_location(loc);
                }
            }
            PromptTarget::AleDay => {
                let ok = t.len() == 10
                    && t.bytes().enumerate().all(|(i, b)| {
                        if i == 4 || i == 7 {
                            b == b'-'
                        } else {
                            b.is_ascii_digit()
                        }
                    });
                if !ok {
                    return Err(format!("not a date: \"{t}\" (YYYY-MM-DD)"));
                }
                svc.show_day(Some(t), now);
            }
            _ => {}
        }
        Ok(())
    }

    /// The toggle state of a menu command (None: not a toggle).
    pub fn ale_toggle_state(&self, cmd: AleCmd) -> Option<bool> {
        let svc = self.ale.as_ref()?;
        let p = svc.prefs();
        match cmd {
            AleCmd::Soundings => Some(p.soundings),
            AleCmd::AmdOnly => Some(svc.amd_only()),
            AleCmd::WatchedOnly => Some(svc.watched_only()),
            AleCmd::Follow => Some(svc.follow()),
            AleCmd::Sound => Some(p.alert_sound),
            AleCmd::Notify => Some(p.notifications),
            AleCmd::Calls => Some(svc.tab == Tab::Calls),
            AleCmd::Stations => Some(svc.tab == Tab::Stations),
            AleCmd::Networks => Some(svc.tab == Tab::Networks),
            AleCmd::Channels => Some(svc.tab == Tab::Channels),
            AleCmd::Regulars => Some(svc.tab == Tab::Regulars),
            _ => None,
        }
    }

    /// Keys for the open F9 menu. Returns whether the menu took the key.
    pub fn ale_menu_key(&mut self, action: crate::ui::run::Action) -> bool {
        use crate::ui::run::Action;
        let Some((top, item)) = self.ale_ui.menu else {
            return false;
        };
        let n = MENUS.len();
        let items = MENUS[top].1.len();
        match action {
            Action::Left => self.ale_ui.menu = Some(((top + n - 1) % n, 0)),
            Action::Right => self.ale_ui.menu = Some(((top + 1) % n, 0)),
            Action::Up => self.ale_ui.menu = Some((top, (item + items - 1) % items)),
            Action::Down => self.ale_ui.menu = Some((top, (item + 1) % items)),
            Action::Enter => self.ale_command(MENUS[top].1[item].cmd),
            Action::Escape | Action::FKey(9) => self.ale_ui.menu = None,
            Action::Quit => {
                self.ale_ui.menu = None;
                self.request_quit();
            }
            _ => {}
        }
        true
    }

    /// The rows of the tab in view.
    fn ale_tab_len(&self) -> usize {
        let Some(svc) = self.ale.as_ref() else {
            return 0;
        };
        match svc.tab {
            Tab::Calls => svc.len(),
            Tab::Stations => svc.stations().len(),
            Tab::Networks => svc.networks().len(),
            Tab::Channels => svc.channel_count(),
            Tab::Regulars => svc.regulars().len(),
        }
    }

    /// Keys for the focused ALE view. Returns whether it took the key.
    pub fn ale_key(&mut self, action: crate::ui::run::Action) -> bool {
        use crate::ui::nav::NavKey;
        use crate::ui::run::Action;
        let side_len = self.ale_tab_len();
        let Some(svc) = self.ale.as_mut() else {
            return false;
        };
        let tab = svc.tab;
        if let Action::Char(c) = action {
            let cmd = match c {
                'r' => Some(AleCmd::Regulars),
                's' if tab == Tab::Regulars => Some(AleCmd::RegularsSort),
                'n' if tab == Tab::Regulars => Some(AleCmd::RegularsShow),
                'p' if tab == Tab::Regulars => Some(AleCmd::RegularsPeriod),
                ' ' if tab == Tab::Networks => Some(AleCmd::ToggleNetwork),
                'f' => Some(AleCmd::Follow),
                '/' => Some(AleCmd::Search),
                'o' => Some(AleCmd::Soundings),
                'k' => Some(AleCmd::NextKind),
                'm' => Some(AleCmd::AmdOnly),
                'w' => Some(AleCmd::WatchedOnly),
                '+' => Some(AleCmd::AddOwn),
                'u' => Some(AleCmd::Update),
                'b' => Some(AleCmd::Sound),
                'a' => Some(AleCmd::Ack),
                'd' => Some(AleCmd::Day),
                't' => Some(AleCmd::Today),
                _ => None,
            };
            if let Some(cmd) = cmd {
                self.ale_command(cmd);
                return true;
            }
            return false;
        }
        let ui = &mut self.ale_ui;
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
            (AlePart::List, Action::Nav(NavKey::Tab)) if ui.detail_open => {
                ui.part = AlePart::Detail
            }
            (AlePart::Detail, Action::Nav(NavKey::BackTab)) => ui.part = AlePart::List,
            (AlePart::Detail, Action::Nav(NavKey::Tab)) => {
                ui.part = AlePart::List;
                return false;
            }
            (_, Action::Nav(_)) => return false,
            (AlePart::List, _) if delta.is_some() => {
                let d = delta.unwrap_or(0);
                let mv = |sel: &mut usize| {
                    *sel = (*sel as isize)
                        .saturating_add(d)
                        .clamp(0, side_len.saturating_sub(1) as isize)
                        as usize;
                };
                match tab {
                    Tab::Calls => match action {
                        Action::Home => svc.first(),
                        Action::End => svc.last(),
                        _ => svc.move_by(d),
                    },
                    Tab::Stations => mv(&mut svc.st_sel),
                    Tab::Networks => mv(&mut svc.net_sel),
                    Tab::Channels => mv(&mut svc.ch_sel),
                    Tab::Regulars => match action {
                        Action::Home => svc.regulars_mut().first(),
                        Action::End => svc.regulars_mut().last(),
                        _ => svc.regulars_mut().move_by(d),
                    },
                }
                ui.detail_scroll = 0;
            }
            (AlePart::Detail, Action::Up) => ui.detail_scroll = ui.detail_scroll.saturating_sub(1),
            (AlePart::Detail, Action::Down) => ui.detail_scroll += 1,
            (AlePart::Detail, Action::PageUp) => {
                ui.detail_scroll = ui.detail_scroll.saturating_sub(dpage)
            }
            (AlePart::Detail, Action::PageDown) => ui.detail_scroll += dpage,
            (AlePart::Detail, Action::Home) => ui.detail_scroll = 0,
            (AlePart::Detail, Action::End) => ui.detail_scroll = usize::MAX / 2,
            (_, Action::Enter) => {
                let cmd = match (tab, ui.part) {
                    (Tab::Stations | Tab::Regulars, AlePart::List) => AleCmd::StationCalls,
                    (Tab::Networks, AlePart::List) => AleCmd::ToggleNetwork,
                    _ => AleCmd::Detail,
                };
                self.ale_command(cmd);
                return true;
            }
            (_, Action::Escape) => {
                self.ale_command(AleCmd::ClearFilters);
                return true;
            }
            (_, Action::Find) => {
                self.ale_command(AleCmd::Search);
                return true;
            }
            (_, Action::ToggleDbAuto) => svc.acknowledge_alert(),
            _ => return false,
        }
        true
    }

    /// Before drawing: keep the selected row inside the list window and the
    /// detail scroll in range.
    pub fn reconcile_ale(&mut self, rows: usize, detail_rows: usize, detail_lines: usize) {
        let n = self.ale_tab_len();
        let ui = &mut self.ale_ui;
        ui.list_rows = rows;
        ui.detail_rows = detail_rows;
        ui.detail_scroll = ui
            .detail_scroll
            .min(detail_lines.saturating_sub(detail_rows));
        let Some(svc) = self.ale.as_mut() else {
            return;
        };
        let last = n.saturating_sub(1);
        let sel = match svc.tab {
            Tab::Calls => svc.selected_row().unwrap_or(last),
            Tab::Stations => {
                svc.st_sel = svc.st_sel.min(last);
                svc.st_sel
            }
            Tab::Networks => {
                svc.net_sel = svc.net_sel.min(last);
                svc.net_sel
            }
            Tab::Channels => {
                svc.ch_sel = svc.ch_sel.min(last);
                svc.ch_sel
            }
            Tab::Regulars => svc.regulars().selected_row().unwrap_or(0),
        };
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

    /// A click on list row `row`.
    pub fn ale_click_row(&mut self, row: usize) {
        self.nav.focus = crate::ui::nav::Focus::WorkArea;
        self.ale_ui.part = AlePart::List;
        let Some(s) = self.ale.as_mut() else {
            return;
        };
        match s.tab {
            Tab::Calls => {
                let again = s.selected_row() == Some(row);
                s.select_row(row);
                if again {
                    self.ale_command(AleCmd::Detail);
                }
            }
            Tab::Stations => s.st_sel = row,
            Tab::Networks => s.net_sel = row,
            Tab::Channels => s.ch_sel = row,
            Tab::Regulars => {
                let again = s.regulars().selected_row() == Some(row);
                s.regulars_mut().select_row(row);
                if again {
                    self.ale_command(AleCmd::Detail);
                }
            }
        }
    }

    /// A click on tab `i` (Calls, Stations, Networks, Channels, Regulars).
    pub fn ale_click_tab(&mut self, i: u8) {
        if let Some(s) = self.ale.as_mut() {
            s.tab = match i {
                0 => Tab::Calls,
                1 => Tab::Stations,
                2 => Tab::Networks,
                3 => Tab::Channels,
                _ => Tab::Regulars,
            };
            self.ale_ui.list_top = 0;
        }
    }
}

/// Who a regular is: its network and name from the tags of its calls.
pub fn regular_who(g: &crate::regulars::Regular) -> String {
    let first = |p: &str| g.tags_of(p).into_iter().next().map(|(t, _)| t);
    let v: Vec<String> = [first("net:"), first("who:"), first("place:")]
        .into_iter()
        .flatten()
        .collect();
    if v.is_empty() {
        "(?)".into()
    } else {
        v.join(", ")
    }
}

/// The detail of the selected regular.
pub fn regular_detail_fields(svc: &AleService) -> Option<Vec<(String, String)>> {
    use crate::ui::regulars_view::counted;
    crate::ui::regulars_view::detail_fields(
        svc.regulars(),
        "Address",
        &regular_who,
        &|g| {
            vec![
                ("Kinds".into(), counted(g, "kind:", 5)),
                ("Called".into(), counted(g, "to:", 6)),
            ]
        },
        svc.tz(),
    )
}

/// `7102`, `4632l Taiwan AF`, `14109.0 u HFN` as a channel and a label.
fn parse_own_channel(t: &str) -> Result<(Channel, String), String> {
    let mut it = t.split_whitespace();
    let first = it.next().ok_or("type the channel's kHz")?;
    let (num, mut lsb) = match first.strip_suffix(['l', 'L']) {
        Some(n) => (n, true),
        None => (first.strip_suffix(['u', 'U']).unwrap_or(first), false),
    };
    let khz: f64 = num
        .parse()
        .ok()
        .filter(|k: &f64| (100.0..=60_000.0).contains(k))
        .ok_or_else(|| format!("not a frequency in kHz: \"{first}\""))?;
    let mut rest: Vec<&str> = it.collect();
    match rest.first().map(|w| w.to_ascii_lowercase()) {
        Some(w) if w == "l" || w == "lsb" => {
            lsb = true;
            rest.remove(0);
        }
        Some(w) if w == "u" || w == "usb" => {
            rest.remove(0);
        }
        _ => {}
    }
    Ok((Channel { khz, lsb }, rest.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_channels_are_typed_with_their_sideband_and_label() {
        let (c, l) = parse_own_channel("4632l Taiwan AF").unwrap();
        assert_eq!((c.khz, c.lsb, l.as_str()), (4632.0, true, "Taiwan AF"));
        let (c, l) = parse_own_channel("14109.0 usb HFN").unwrap();
        assert_eq!((c.khz, c.lsb, l.as_str()), (14109.0, false, "HFN"));
        let (c, _) = parse_own_channel("7102 L").unwrap();
        assert!(c.lsb);
        assert!(parse_own_channel("").is_err());
        assert!(parse_own_channel("abc").is_err());
        assert!(parse_own_channel("5").is_err());
    }
}
