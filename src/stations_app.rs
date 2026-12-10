//! The Stations module in the app (spec 54): the per-turn sync, tuning a
//! station, copying it to bookmarks, the schedule file.

use crate::app::{AppState, PromptTarget};
use crate::bookmarks::model::Bookmark;
use crate::eibi::Days;
use crate::eibi::module::{StationsRequest, utc_date};
use crate::ui::prompt::TextPrompt;

/// The strip key's list number of a station (its entry is the second
/// number); bookmarks' lists are below it.
pub const STRIP_LIST: usize = usize::MAX;

/// The strip colour of stations on air; maybe on air ones are dark grey.
pub const STATION_COLOR: ratatui::style::Color = ratatui::style::Color::Rgb(0x5f, 0xaf, 0xd7);

/// Today's UTC date.
pub fn today() -> (i32, u32, u32) {
    let unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    utc_date(unix)
}

impl AppState {
    /// Each UI turn: the module follows the active VFO (spec 54.3).
    pub fn sync_stations(&mut self, check_disk: bool) {
        let hz = self.radio.active().frequency_hz;
        self.stations.utc_offset_min = self.utc_offset_min;
        self.stations.tick(self.utc, hz, self.location, check_disk);
        if self.work_owner == crate::ui::page::WorkOwner::Stations {
            self.stations.page_follow(self.utc, false);
        }
    }

    /// Act on what the module asked for.
    pub fn stations_request(&mut self, req: StationsRequest) {
        match req {
            StationsRequest::None => {}
            StationsRequest::OpenPage => self.open_page(crate::ui::page::WorkOwner::Stations),
            StationsRequest::Tune(i) => self.tune_station(i),
            StationsRequest::Show(i) => {
                if self
                    .open_pages
                    .contains(&crate::ui::page::WorkOwner::Stations)
                {
                    self.stations.page_select_entry(i, self.utc);
                }
            }
            StationsRequest::Copy(i) => self.copy_station(i),
            StationsRequest::ChooseFile => self.open_stations_file_prompt(),
        }
    }

    /// Whether keys type into a filter of the Stations page (shown).
    pub fn stations_page_typing(&self) -> bool {
        self.stations.page.editing.is_some()
            && self.work_owner == crate::ui::page::WorkOwner::Stations
            && self.page_shown()
    }

    /// Whether the strip shows stations (the module on, `On strip`).
    pub fn stations_on_strip(&self) -> bool {
        self.stations.cfg.on && self.stations.cfg.on_strip
    }

    /// The strip's rows on screen: none when it shows neither bookmarks
    /// nor stations (spec 53, 54.6).
    pub fn strip_rows_shown(&self) -> u16 {
        if self.bookmarks.enabled || self.stations_on_strip() {
            self.bookmarks.strip_rows
        } else {
            0
        }
    }

    /// The stations on air (or maybe) in the spectrum's span, for the
    /// strip (spec 54.6).
    pub fn station_strip_items(&self) -> Vec<crate::ui::bookmark_strip::StripItem> {
        use crate::eibi::OnAir;
        if !self.stations_on_strip() {
            return Vec::new();
        }
        let Some(d) = &self.stations.data else {
            return Vec::new();
        };
        let s = &d.schedule;
        let win = self.main_window();
        let half = win.span_hz / 2.0;
        let sel = self.stations.selected();
        s.between(
            (win.center_hz - half) / 1000.0,
            (win.center_hz + half) / 1000.0,
        )
        .filter_map(|i| {
            let e = &s.entries[i];
            let air = s.on_air(e, self.utc);
            (air != OnAir::No).then(|| crate::ui::bookmark_strip::StripItem {
                key: (STRIP_LIST, i),
                hz: e.khz * 1000.0,
                label: s.s(e.station).to_string(),
                online: air == OnAir::Yes,
                selected: sel == Some(i),
                color: Some(if air == OnAir::Yes {
                    STATION_COLOR
                } else {
                    crate::ui::bookmark_strip::BOOKMARK_GREY
                }),
            })
        })
        .collect()
    }

    /// The module's `[x]`: on (read the schedule) or off (drop it).
    pub fn toggle_stations(&mut self) {
        let on = !self.stations.cfg.on;
        self.stations.set_on(on);
    }

    /// Entry `i` as a bookmark: the station, its frequency and tuning (the
    /// VFO type with no settings of its own, so the VFO keeps its saved
    /// ones for that type; Voice with the mode; a type not usable here:
    /// Voice in the mode it is heard in, spec 54.13); its
    /// time when its slots make one window, else all day; country, target
    /// and site; the languages and times in the notes (spec 54.5).
    pub fn station_bookmark(&self, i: usize) -> Option<Bookmark> {
        let d = self.stations.data.as_ref()?;
        let s = &d.schedule;
        let e = s.entries.get(i)?;
        let tuning = e.tuning;
        let (vfo_type, settings) = match tuning {
            crate::eibi::tuning::Tuning::Voice(_) => (crate::vfo::types::VOICE, None),
            t if crate::vfo::types::usable(t.vfo_type()).is_some() => {
                (t.vfo_type(), Some(crate::vfo::types::Settings::new()))
            }
            _ => (crate::vfo::types::VOICE, None),
        };
        let settings = settings.unwrap_or_else(|| {
            crate::vfo::types::voice::VoiceSettings::for_mode(tuning.voice_mode()).to_settings()
        });
        let mut bm = Bookmark {
            name: s.s(e.station).to_string(),
            frequency_hz: (e.khz * 1000.0).round() as u64,
            vfo_type: vfo_type.to_string(),
            settings,
            ..Default::default()
        };
        let windows = s.windows(e);
        if let [w] = windows.as_slice() {
            let all_day = w.start == w.end || (w.start == 0 && w.end == 2400);
            if !all_day {
                bm.start_utc = w.start;
                bm.end_utc = w.end % 2400;
            }
            if let Days::Mask(m) = w.days {
                bm.days = std::array::from_fn(|k| m & (1 << k) != 0);
            }
        }
        let country = d
            .readme
            .as_ref()
            .and_then(|r| r.countries.get(s.s(e.itu)))
            .map_or_else(|| s.s(e.itu).to_string(), |c| c.clone());
        let site = d
            .readme
            .as_ref()
            .and_then(|r| s.site_now(e, r, self.utc))
            .map(|x| x.name.clone());
        let mut geo = vec![country];
        let targets = s.targets(e);
        if !targets.is_empty() {
            geo.push(format!("to {targets}"));
        }
        geo.extend(site.map(|x| format!("from {x}")));
        bm.geoinfo = geo.join(", ");
        bm.notes = format!(
            "EiBi {}: {} {}",
            s.header.season,
            s.languages(e),
            s.times(e)
        )
        .trim()
        .to_string();
        Some(bm)
    }

    /// Tune the active VFO to entry `i` (its mode, then its frequency).
    pub fn tune_station(&mut self, i: usize) {
        let Some(bm) = self.station_bookmark(i) else {
            return;
        };
        if self.global_editing {
            self.global_editing = false;
            self.center_freq.cancel();
        }
        if !self.radio.apply_type_settings(&bm.vfo_type, &bm.settings) {
            self.show_notice("Stop recording to tune a station".into());
            return;
        }
        self.tune_active_to(bm.frequency_hz);
        self.report_event(
            crate::report::model::Level::Info,
            crate::report::model::Category::User,
            format!(
                "Tuned station {} ({} kHz)",
                bm.name,
                bm.frequency_hz as f64 / 1000.0
            ),
            None,
        );
    }

    /// Copy entry `i` to the bookmarks: the editor opens on it, in the
    /// selected list (spec 54.5). A second copy of the same station is
    /// another bookmark (its name gets a number).
    pub fn copy_station(&mut self, i: usize) {
        let Some(mut bm) = self.station_bookmark(i) else {
            return;
        };
        if bm.settings.is_empty()
            && let Some(t) = crate::vfo::types::lookup(&bm.vfo_type)
        {
            bm.settings = t.defaults();
        }
        if self.bookmarks.list_index().is_none() {
            let _ = self
                .bookmarks
                .create_list(crate::bookmarks::model::DEFAULT_LIST);
        }
        let Some(list) = self.bookmarks.list_index() else {
            return;
        };
        bm.name = self.bookmarks.unique_bookmark_name(list, &bm.name);
        self.bm_editor = Some(crate::bookmarks::editor::BookmarkEditor::new(
            &bm,
            None,
            list,
            self.bookmarks.list_names(),
        ));
    }

    /// The page's keys (spec 54.4); true when taken.
    pub fn stations_page_key(&mut self, action: crate::ui::run::Action) -> bool {
        use crate::ui::run::Action;
        let n = self.stations.page_list(self.utc).len();
        let page = crate::eibi::module::LIST_ROWS as i64 * 3;
        let m = &mut self.stations;
        match action {
            Action::Up => m.page_move(-1, n),
            Action::Down => m.page_move(1, n),
            Action::PageUp => m.page_move(-page, n),
            Action::PageDown => m.page_move(page, n),
            Action::Home => m.page.cursor = 0,
            Action::End => m.page.cursor = n.saturating_sub(1),
            // ENTER tunes like a second click: not with `Don't navigate`
            Action::Enter if self.stations.cfg.no_navigate => {}
            Action::Enter => self.stations_page_fkey(6),
            Action::Find => self.stations_page_fkey(7),
            _ => return false,
        }
        true
    }

    /// The page's function keys (`stations_page::FKEYS`).
    pub fn stations_page_fkey(&mut self, n: u8) {
        let sel = self.stations.page_selected(self.utc);
        match n {
            1 => self.toggle_help(),
            2 => self.stations.page.toggle_freq_wide(),
            3 => self.open_stations_file_prompt(),
            4 => {
                if let Some(i) = sel {
                    self.copy_station(i);
                }
            }
            5 => self.stations.start_update(today()),
            6 => {
                if let Some(i) = sel {
                    self.tune_station(i);
                }
            }
            7 => self
                .stations
                .page
                .begin(crate::eibi::module::PageFind::Name),
            8 => self.stations.page.toggle_now(),
            9 => self.stations.cfg.local_time = !self.stations.cfg.local_time,
            _ => {}
        }
    }

    /// A button of the page (`eibi::module::PAGE_BUTTONS`, then 5 for
    /// `[Now]` by the time field).
    pub fn stations_page_button(&mut self, b: u8) {
        match b {
            0 => self.open_stations_file_prompt(),
            1 => self.stations.start_update(today()),
            2 => {
                let r = self
                    .stations
                    .press(crate::eibi::module::StationsButton::Lookup, today());
                self.stations_request(r);
            }
            3 => self.stations.cfg.on_strip = !self.stations.cfg.on_strip,
            4 => self.stations_page_fkey(9),
            5 => self.stations_page_fkey(8),
            crate::eibi::module::PAGE_FREQ_WIDE => self.stations_page_fkey(2),
            crate::eibi::module::PAGE_NO_NAVIGATE => {
                self.stations.cfg.no_navigate = !self.stations.cfg.no_navigate;
            }
            _ => {}
        }
    }

    /// Ask for the schedule file (with `[Browse…]`).
    pub fn open_stations_file_prompt(&mut self) {
        let value = self
            .stations
            .cfg
            .path
            .clone()
            .unwrap_or_else(|| format!("{}/", crate::eibi::module::default_dir().display()));
        let mut p = TextPrompt::new("EiBi schedule file (freq-Xzz.txt or sked-Xzz.csv)", value);
        p.input.end();
        self.prompt = Some(p);
        self.prompt_target = Some(PromptTarget::StationsFile);
    }

    /// The prompt's file: it must exist; read it.
    pub fn stations_file_entered(&mut self, text: &str) -> Result<(), String> {
        let t = text.trim();
        if !t.is_empty() {
            let p = crate::app::expand_home(t);
            if !std::path::Path::new(&p).is_file() {
                return Err(format!("not a file: {t}"));
            }
        }
        self.stations.set_path(t.to_string());
        if !self.stations.cfg.on && !t.is_empty() {
            self.stations.set_on(true);
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::eibi::module::Loaded;
    use crate::eibi::{Readme, Schedule};
    use std::sync::Arc;

    pub fn with_stations() -> AppState {
        let mut s = AppState::default();
        s.stations.data = Some(Arc::new(Loaded {
            schedule: Schedule::parse(
                "BC B26 - t
765           0000-0900       CHN CNR5 Cross-Strait Radio  M   TWN         f
765           0900-1705       CHN CNR5 Cross-Strait Radio  M   TWN         f
1566          1955-2010 Mo    SWZ Trans World Radio        DEN WAf         /BEN-p
1566          1955-2010 Sa    SWZ Trans World Radio        DIT WAf         /BEN-p
2598          0000-2400 USB   CAN VOK Labrador Coastguard  E   CAN         sa
",
            ),
            readme: Some(Readme::parse(
                "   II) Country codes.\n   CHN  China\n   IV) Transmitter site codes.\n   CHN: f-Fuzhou 26N05-119E18\n",
            )),
            ..Default::default()
        }));
        s
    }

    fn index(s: &AppState, name: &str) -> usize {
        let d = s.stations.data.as_ref().unwrap();
        d.schedule
            .entries
            .iter()
            .position(|e| d.schedule.s(e.station) == name)
            .unwrap()
    }

    #[test]
    fn a_station_becomes_a_bookmark() {
        let s = with_stations();
        let bm = s
            .station_bookmark(index(&s, "CNR5 Cross-Strait Radio"))
            .unwrap();
        assert_eq!(bm.frequency_hz, 765_000);
        assert_eq!((bm.start_utc, bm.end_utc), (0, 1705));
        assert_eq!(bm.days, [true; 7]);
        assert_eq!(bm.geoinfo, "China, to TWN, from Fuzhou");
        assert_eq!(bm.notes, "EiBi B26: M 0000-1705");
        // two windows: all day, the times in the notes
        let twr = s.station_bookmark(index(&s, "Trans World Radio")).unwrap();
        assert_eq!((twr.start_utc, twr.end_utc), (0, 0));
        assert!(
            twr.notes.contains("1955-2010 Mo, 1955-2010 Sa"),
            "{}",
            twr.notes
        );
        let vok = s
            .station_bookmark(index(&s, "VOK Labrador Coastguard"))
            .unwrap();
        assert_eq!((vok.start_utc, vok.end_utc), (0, 0));
        assert_eq!(
            crate::vfo::types::voice::VoiceSettings::from_settings(&vok.settings).mode,
            crate::vfo::model::Mode::Usb
        );
    }

    #[test]
    fn dont_navigate_keeps_clicks_and_enter_on_the_page_from_tuning() {
        let mut s = with_stations();
        s.stations.cfg.no_navigate = true;
        s.open_page(crate::ui::page::WorkOwner::Stations);
        let f0 = s.radio.active().frequency_hz;
        let vok = index(&s, "VOK Labrador Coastguard");
        s.stations.page.cursor = s
            .stations
            .page_list(s.utc)
            .iter()
            .position(|&e| e == vok)
            .unwrap();
        s.stations_page_key(crate::ui::run::Action::Enter);
        assert_eq!(s.radio.active().frequency_hz, f0, "ENTER does not tune");
        s.stations_page_fkey(6);
        assert_eq!(s.radio.active().frequency_hz, 2_598_000, "F6 does");
        // the page's checkboxes
        s.stations_page_button(crate::eibi::module::PAGE_NO_NAVIGATE);
        assert!(!s.stations.cfg.no_navigate);
        s.stations_page_button(crate::eibi::module::PAGE_FREQ_WIDE);
        assert!(s.stations.page.freq_wide);
        s.stations_page_fkey(2);
        assert!(!s.stations.page.freq_wide, "F2 too");
    }

    #[test]
    fn dont_navigate_keeps_the_vfo_but_the_manager_shows_the_station() {
        let mut s = with_stations();
        s.utc = crate::bookmarks::model::UtcNow {
            hhmm: 300,
            weekday: 5,
        };
        s.stations.cfg.no_navigate = true;
        s.tune_active_to(1_566_000);
        s.sync_stations(false);
        s.open_page(crate::ui::page::WorkOwner::Stations);
        let sel = s.stations.selected().unwrap();
        assert_eq!(s.stations.page_selected(s.utc), Some(sel), "follows");
        // the page moved by hand, then the panel's second click (or ENTER)
        let n = s.stations.page_list(s.utc).len();
        s.stations.page_move(1, n);
        assert_ne!(s.stations.page_selected(s.utc), Some(sel));
        let f0 = s.radio.active().frequency_hz;
        let req = s.stations.click_tune_request();
        s.stations_request(req);
        assert_eq!(s.radio.active().frequency_hz, f0, "the VFO stays");
        assert_eq!(
            s.stations.page_selected(s.utc),
            Some(sel),
            "Manager shows it"
        );
    }

    #[test]
    fn copying_twice_makes_two_bookmarks() {
        let mut s = with_stations();
        let i = index(&s, "CNR5 Cross-Strait Radio");
        s.copy_station(i);
        s.editor_outcome(crate::bookmarks::editor::EditorOutcome::Apply);
        assert!(s.bm_editor.is_none(), "saved");
        s.copy_station(i);
        s.editor_outcome(crate::bookmarks::editor::EditorOutcome::Apply);
        let l = s.bookmarks.list_index().unwrap();
        let names: Vec<&str> = s.bookmarks.store.lists[l]
            .bookmarks
            .iter()
            .map(|b| b.name.as_str())
            .filter(|n| n.starts_with("CNR5"))
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");
    }

    #[test]
    fn tuning_a_station_sets_mode_and_frequency() {
        let mut s = with_stations();
        s.tune_station(index(&s, "VOK Labrador Coastguard"));
        assert_eq!(s.radio.active().frequency_hz, 2_598_000);
        assert_eq!(s.radio.active().mode, crate::vfo::model::Mode::Usb);
    }

    #[test]
    fn tuning_a_utility_or_a_fax_station_by_its_name_and_band() {
        let mut s = AppState::default();
        s.stations.data = Some(Arc::new(Loaded {
            schedule: Schedule::parse(
                "BC B26 - t
2860          0000-2400       IRL Shannon Aeradio I        E   NAO         s
3855          0000-2400       D   DWD Pinneberg Met Fax        E   Eu          p
",
            ),
            ..Default::default()
        }));
        s.tune_station(index(&s, "Shannon Aeradio I"));
        assert_eq!(s.radio.active().vfo_type, crate::vfo::types::VOICE);
        assert_eq!(s.radio.active().mode, crate::vfo::model::Mode::Usb);
        s.tune_station(index(&s, "DWD Pinneberg Met Fax"));
        assert_eq!(s.radio.active().vfo_type, crate::vfo::types::FAX);
        assert_eq!(s.radio.active().frequency_hz, 3_855_000);
        // a copy carries the type's settings for the editor
        let bm = s
            .station_bookmark(index(&s, "DWD Pinneberg Met Fax"))
            .unwrap();
        assert_eq!(bm.vfo_type, crate::vfo::types::FAX);
    }

    #[test]
    fn the_open_page_follows_the_modules_station() {
        use crate::eibi::module::PageFind;
        let mut s = with_stations();
        s.utc = crate::bookmarks::model::UtcNow {
            hhmm: 300,
            weekday: 5,
        };
        s.tune_active_to(1_566_000);
        s.sync_stations(false);
        let twr = s.stations.selected().unwrap();
        // a name filter hiding it is cleared; `o` opens as [Manager] does
        s.stations.page.begin(PageFind::Name);
        for c in "vok".chars() {
            s.stations.page.type_char(c);
        }
        s.stations.page.end(true);
        s.nav.focus = crate::ui::nav::Focus::Stations;
        s.open_focused_page();
        assert_eq!(s.stations.page_selected(s.utc), Some(twr));
        assert!(s.stations.page.name.is_empty());
        assert_eq!(
            s.stations.page.scroll.get(),
            s.stations.page.cursor,
            "at the top"
        );
        // the page's own moves stay while the module's station is the same
        let n = s.stations.page_list(s.utc).len();
        s.stations.page_move(2, n);
        s.sync_stations(false);
        assert_ne!(s.stations.page_selected(s.utc), Some(twr));
        // tuning elsewhere: the page goes to the new lookup's first station
        s.tune_active_to(2_598_000);
        s.sync_stations(false);
        assert_eq!(
            s.stations.page_selected(s.utc),
            Some(index(&s, "VOK Labrador Coastguard"))
        );
        // a click on the second row of the module's search: the page
        // follows at once
        s.stations.begin_find();
        for c in "radio".chars() {
            assert!(s.stations.filter.insert(c));
        }
        s.stations.end_find(true);
        s.sync_stations(false);
        assert!(s.stations.shown().len() >= 2);
        assert_eq!(s.stations.page_selected(s.utc), s.stations.selected());
        s.stations.click_row(1);
        s.sync_stations(false);
        let second = s.stations.shown()[1].entry;
        assert_eq!(s.stations.page_selected(s.utc), Some(second));
        // closed, the page is left alone
        s.close_page();
        s.stations.click_row(0);
        s.sync_stations(false);
        assert_eq!(s.stations.page_selected(s.utc), Some(second));
    }

    #[test]
    fn the_title_checkbox_keys_and_the_strip() {
        use crate::ui::run::{Action, apply_action};
        let mut s = with_stations();
        s.utc = crate::bookmarks::model::UtcNow {
            hhmm: 300,
            weekday: 5,
        };
        s.tune_active_to(765_000);
        s.sync_stations(false);
        // focus the module: `/` finds there, not in Bookmarks
        s.nav.focus = crate::ui::nav::Focus::Stations;
        apply_action(&mut s, Action::Find);
        assert!(s.stations.is_filter_editing());
        assert!(!s.bookmarks.is_filter_editing());
        for c in "vok".chars() {
            apply_action(&mut s, Action::Char(c));
        }
        apply_action(&mut s, Action::Enter);
        s.sync_stations(false);
        assert_eq!(s.stations.shown().len(), 1);
        apply_action(&mut s, Action::FKey(6));
        assert_eq!(s.radio.active().frequency_hz, 2_598_000);
        // the strip: stations when On strip, the strip shown even with
        // bookmarks off
        s.bookmarks.enabled = false;
        assert_eq!(s.strip_rows_shown(), 0);
        s.stations.cfg.on_strip = true;
        assert_eq!(s.strip_rows_shown(), s.bookmarks.strip_rows);
        s.tune_active_to(765_000);
        let items = s.station_strip_items();
        assert!(
            items
                .iter()
                .any(|i| i.label == "CNR5 Cross-Strait Radio" && i.key.0 == STRIP_LIST),
            "{items:?}"
        );
        // the title's checkbox switches the module off
        let (rows, hits) = {
            let mut t =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 60)).unwrap();
            let mut hits = crate::ui::mouse::HitMap::default();
            t.draw(|f| hits = crate::ui::render::render_with_hits(f, &s))
                .unwrap();
            let b = t.backend().buffer().clone();
            let rows: Vec<String> = (0..60)
                .map(|y| (0..120).map(|x| b[(x, y)].symbol().to_string()).collect())
                .collect();
            (rows, hits)
        };
        let (y, line) = rows
            .iter()
            .enumerate()
            .find(|(_, r)| r.contains("Stations [x]"))
            .expect("the module's title");
        let x = line[..line.find("[x]").unwrap()].chars().count() as u16;
        let target = hits.hit(x + 1, y as u16);
        assert_eq!(target, Some(crate::ui::mouse::HitTarget::StationsEnable));
        s.toggle_stations();
        assert!(s.stations.data.is_none());
        assert!(s.station_strip_items().is_empty());
    }
}
