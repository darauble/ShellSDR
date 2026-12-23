//! The RTTY VFO in the app (0.4.29): the text session of each RTTY VFO,
//! the messages of all of them (0.4.31, `rtty::messages`), the settings
//! its keys move, the pairs the user adds and removes, and the Work Area
//! view's commands. The view is drawn by `ui::rtty_view`.

use serde_json::json;
use std::cell::Cell;

use crate::app::{AppState, PromptTarget};
use crate::rtty::messages::{Log, Source};
use crate::rtty::pairs::{self, Pair};
use crate::rtty::session::Session;
use crate::vfo::types::rtty::{self as rtype, SQUELCH_MAX};
use crate::vfo::types::{DataItem, RTTY};

/// What a function key or menu item does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RttyCmd {
    Help,
    Save,
    NextPair,
    PrevPair,
    Reverse,
    Afc,
    Uos,
    AddPair,
    RemovePair,
    SqlDown,
    SqlUp,
    Menu,
    Follow,
    Clear,
    About,
    /// Save the live text: what is open goes to the list (0.6.38-b).
    SaveLive,
    /// Messages / Live (0.4.31).
    Mode,
    PrevDay,
    NextDay,
    /// The Regulars list, its order, filter and period (SPECIFICATION.md 61).
    Regulars,
    RegularsSort,
    RegularsShow,
    RegularsPeriod,
}

/// The function-key bar, left to right.
pub const FKEYS: [(u8, RttyCmd); 9] = [
    (1, RttyCmd::Help),
    (2, RttyCmd::Save),
    (3, RttyCmd::NextPair),
    (4, RttyCmd::Reverse),
    (5, RttyCmd::Afc),
    (6, RttyCmd::AddPair),
    (7, RttyCmd::SqlDown),
    (8, RttyCmd::SqlUp),
    (9, RttyCmd::Menu),
];

/// One menu item: its label, its key hint, and its command.
pub struct MenuItem {
    pub label: &'static str,
    pub key: &'static str,
    pub cmd: RttyCmd,
}

const fn item(label: &'static str, key: &'static str, cmd: RttyCmd) -> MenuItem {
    MenuItem { label, key, cmd }
}

/// The F9 menu bar: titles and their items.
pub const MENUS: [(&str, &[MenuItem]); 4] = [
    (
        "Text",
        &[
            item("Messages / Live", "v", RttyCmd::Mode),
            item("Previous day", "p", RttyCmd::PrevDay),
            item("Next day", "n", RttyCmd::NextDay),
            item("Save the text", "F2", RttyCmd::Save),
            item("Follow the newest", "End", RttyCmd::Follow),
            item("Clear the live text", "c", RttyCmd::Clear),
            item("Save live text to the list", "", RttyCmd::SaveLive),
            item("Regulars / Messages", "r", RttyCmd::Regulars),
            item("Regulars: sort", "s", RttyCmd::RegularsSort),
            item("Regulars: all/new/gone", "n", RttyCmd::RegularsShow),
            item("Regulars: period", "p", RttyCmd::RegularsPeriod),
        ],
    ),
    (
        "Modem",
        &[
            item("Next pair", "F3", RttyCmd::NextPair),
            item("Previous pair", "", RttyCmd::PrevPair),
            item("Reverse", "F4", RttyCmd::Reverse),
            item("AFC", "F5", RttyCmd::Afc),
            item("Unshift on space", "", RttyCmd::Uos),
            item("Squelch -1 dB", "F7", RttyCmd::SqlDown),
            item("Squelch +1 dB", "F8", RttyCmd::SqlUp),
        ],
    ),
    (
        "Pairs",
        &[
            item("Add a pair...", "F6", RttyCmd::AddPair),
            item("Remove this pair", "", RttyCmd::RemovePair),
        ],
    ),
    (
        "Help",
        &[
            item("Keys", "F1", RttyCmd::Help),
            item("About", "", RttyCmd::About),
        ],
    ),
];

/// What the view shows (0.4.31).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RttyMode {
    /// The entries of a day and the selected one's text.
    #[default]
    Messages,
    /// Everything received since the VFO became RTTY, as it comes.
    Live,
    /// The stations heard on many days (SPECIFICATION.md 61).
    Regulars,
}

/// The part of the Messages view the keys move (Tab switches).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RttyPart {
    #[default]
    List,
    Detail,
}

/// The RTTY view's own UI state.
#[derive(Debug, Clone, Default)]
pub struct RttyUi {
    pub mode: RttyMode,
    pub part: RttyPart,
    /// The selected entry's text: rows scrolled from its top (`usize::MAX`:
    /// its end, for an entry being received).
    pub detail_top: usize,
    /// The most rows the text can be scrolled (set by the view).
    pub detail_max: Cell<usize>,
    /// Rows of the list and of the text the view showed last frame.
    pub list_rows: Cell<usize>,
    pub detail_rows: Cell<usize>,
    /// The open F9 menu: (title, item).
    pub menu: Option<(usize, usize)>,
    /// The latest notice and when it goes away (Unix seconds).
    pub notice: Option<(String, u64)>,
    /// Text rows scrolled back from the newest (0 = follow).
    pub back: usize,
    /// The most rows there are to scroll back (set by the view).
    pub back_max: Cell<usize>,
    /// Text rows the view showed last frame.
    pub rows: Cell<usize>,
}

/// How long a notice stays (s).
const NOTICE_SECS: u64 = 6;

impl AppState {
    /// Whether the active VFO is an RTTY receiver.
    pub fn rtty_active(&self) -> bool {
        self.radio.active().vfo_type == RTTY
    }

    /// Whether the RTTY view is on screen (it then takes the F-keys).
    pub fn rtty_view_shown(&self) -> bool {
        self.rtty_active() && self.vfo_view_visible
    }

    fn rtty_config(&self) -> crate::rtty::decoder::Config {
        rtype::config(&self.radio.active().type_settings())
    }

    fn rtty_set(&mut self, key: &str, value: serde_json::Value) {
        let mut s = self.radio.active().type_settings();
        s.insert(key.into(), value);
        self.radio.set_active_type_settings(&s);
    }

    pub fn rtty_notice(&mut self, text: String) {
        self.rtty_ui.notice = Some((text, self.now_secs + NOTICE_SECS));
    }

    /// The messages log, kept while any VFO is RTTY: its folder follows
    /// the settings; a VFO that stopped being RTTY (or went) has what it
    /// had open closed.
    fn sync_rtty_log(&mut self, now: i64) {
        let Some(settings) = self.type_vfo(RTTY).map(|v| v.type_settings()) else {
            if let Some(mut l) = self.rtty_log.take() {
                l.flush();
            }
            return;
        };
        let rec = std::path::PathBuf::from(crate::app::expand_home(self.rec_dir_of(RTTY)));
        let dir = rtype::message_dir(&settings, &rec);
        let log = self
            .rtty_log
            .get_or_insert_with(|| Log::new(dir.clone(), crate::dsc_app::local_tz(), now));
        if log.dir() != dir {
            log.set_dir(dir);
        }
        for name in log.vfos() {
            let on = self
                .radio
                .vfos()
                .iter()
                .any(|v| v.name == name && v.enabled && v.vfo_type == RTTY);
            if !on {
                log.close_vfo(&name);
            }
        }
        if let Some(e) = log.take_error() {
            self.rec_error = Some(e);
        }
    }

    /// The once a second look at today's day file: what another program
    /// (DSQrust) appended shows, as in NAVTEX's list.
    pub fn follow_rtty_log(&mut self, now: i64) {
        let regulars = self.rtty_ui.mode == RttyMode::Regulars && self.rtty_view_shown();
        let home = self.location;
        if let Some(l) = self.rtty_log.as_mut() {
            l.follow_disk(now);
            if regulars {
                l.tick_regulars(now, home);
            }
        }
    }

    /// Keep the session in step with the VFO: made when the VFO becomes
    /// RTTY, dropped when it stops being one; the messages log too.
    pub fn sync_rtty(&mut self, now: i64) {
        self.sync_rtty_log(now);
        if !self.rtty_active() {
            if self.rtty.is_some() {
                self.rtty = None;
                self.rtty_ui.menu = None;
            }
            return;
        }
        self.rtty.get_or_insert_with(Session::new);
        if self
            .rtty_ui
            .notice
            .as_ref()
            .is_some_and(|(_, until)| (now.max(0) as u64) >= *until)
        {
            self.rtty_ui.notice = None;
        }
    }

    /// Text from the engine to the session.
    pub fn rtty_receive(&mut self, items: Vec<DataItem>, now: f64) {
        if items.is_empty() {
            return;
        }
        if self.rtty.is_none() {
            self.sync_rtty(now as i64);
        }
        let played = self.dsc_file_time();
        let time = played.as_ref().map_or(now, |(at, _, _)| *at);
        let src = {
            let v = self.radio.active();
            let c = self.rtty_config();
            Source {
                vfo: v.name.clone(),
                khz: v.frequency_hz as f64 / 1000.0,
                pair: format!(
                    "{}{}",
                    c.pair.name(),
                    if c.reverse { " reverse" } else { "" }
                ),
                file: played.map(|(_, ts, name)| (name, ts)),
            }
        };
        if self.rtty_log.is_none() {
            self.sync_rtty_log(time as i64);
        }
        let follow = self.rtty_log.as_ref().is_some_and(Log::follow);
        let (Some(svc), Some(log)) = (self.rtty.as_mut(), self.rtty_log.as_mut()) else {
            return;
        };
        for item in items {
            if let DataItem::RttyText {
                text,
                afc_hz,
                snr_db,
                sync,
            } = item
            {
                svc.push(&text, afc_hz, snr_db, sync, time);
                log.push(&src, &text, time);
                log.tick(&src.vfo, time);
            }
        }
        // a new entry selected as it comes: its text from the top, the
        // one being received at its end
        if follow && self.rtty_ui.part == RttyPart::List {
            self.rtty_ui.detail_top = self.rtty_detail_start();
        }
    }

    /// Where the selected entry's text starts in view: the end of one
    /// being received, else its top.
    fn rtty_detail_start(&self) -> usize {
        let open = self.rtty_log.as_ref().and_then(|l| {
            let i = l.selected()?;
            l.row(i).map(|r| r.open)
        });
        if open == Some(true) { usize::MAX } else { 0 }
    }

    fn rtty_select_by(&mut self, d: isize) {
        if let Some(l) = self.rtty_log.as_mut() {
            l.move_by(d);
        }
        self.rtty_ui.detail_top = self.rtty_detail_start();
    }

    /// The header of a recording or a saved text.
    fn rtty_header(&self) -> String {
        let v = self.radio.active();
        let c = self.rtty_config();
        format!(
            "RTTY {}{}, {:.3} kHz, VFO {}",
            c.pair.name(),
            if c.reverse { " reverse" } else { "" },
            v.frequency_hz as f64 / 1000.0,
            v.name
        )
    }

    /// A function key (only for the RTTY view).
    pub fn rtty_fkey(&mut self, n: u8) {
        if !self.rtty_view_shown() {
            return;
        }
        if let Some((_, cmd)) = FKEYS.iter().find(|(k, _)| *k == n) {
            self.rtty_command(*cmd);
        }
    }

    fn rtty_step_pair(&mut self, by: isize) {
        let all = pairs::all();
        let cur = self.rtty_config().pair.name();
        let n = all.len() as isize;
        let next = match all.iter().position(|p| p.name() == cur) {
            Some(i) => all[(i as isize + by).rem_euclid(n) as usize],
            None => all[0],
        };
        self.rtty_set(rtype::PAIR, json!(next.name()));
        self.rtty_notice(format!("pair {}", next.name()));
    }

    /// Carry out a command of the view.
    pub fn rtty_command(&mut self, cmd: RttyCmd) {
        self.rtty_ui.menu = None;
        let c = self.rtty_config();
        match cmd {
            RttyCmd::Help => self.toggle_help(),
            RttyCmd::Save => self.rtty_save(),
            RttyCmd::NextPair => self.rtty_step_pair(1),
            RttyCmd::PrevPair => self.rtty_step_pair(-1),
            RttyCmd::Reverse => {
                self.rtty_set(rtype::REVERSE, json!(!c.reverse));
                self.rtty_notice(if c.reverse { "normal" } else { "reverse" }.into());
            }
            RttyCmd::Afc => self.rtty_set(rtype::AFC, json!(!c.afc)),
            RttyCmd::Uos => self.rtty_set(rtype::UOS, json!(!c.uos)),
            RttyCmd::SqlDown | RttyCmd::SqlUp => {
                let step = if cmd == RttyCmd::SqlUp { 1 } else { -1 };
                let sql = (c.squelch_db.round() as i64 + step).clamp(0, SQUELCH_MAX);
                self.rtty_set(rtype::SQUELCH, json!(sql));
                self.rtty_notice(if sql == 0 {
                    "squelch off".into()
                } else {
                    format!("squelch {sql} dB")
                });
            }
            RttyCmd::AddPair => {
                self.prompt = Some(crate::ui::prompt::TextPrompt::new(
                    "New pair: baud/shift, e.g. 75/850",
                    String::new(),
                ));
                self.prompt_target = Some(PromptTarget::RttyAddPair);
            }
            RttyCmd::RemovePair => {
                let p = c.pair;
                match pairs::remove(p) {
                    Ok(()) => self.rtty_notice(format!(
                        "{} removed from the list (this VFO keeps it)",
                        p.name()
                    )),
                    Err(e) => self.rtty_notice(e),
                }
            }
            RttyCmd::Menu => self.rtty_ui.menu = Some((0, 0)),
            RttyCmd::Follow => match self.rtty_ui.mode {
                RttyMode::Live => self.rtty_ui.back = 0,
                RttyMode::Regulars => {
                    if let Some(l) = self.rtty_log.as_mut() {
                        l.regulars_mut().last();
                    }
                }
                RttyMode::Messages => {
                    if let Some(l) = self.rtty_log.as_mut() {
                        l.set_follow(true);
                    }
                    self.rtty_ui.detail_top = self.rtty_detail_start();
                }
            },
            RttyCmd::Mode => {
                self.rtty_ui.mode = match self.rtty_ui.mode {
                    RttyMode::Messages => RttyMode::Live,
                    RttyMode::Live | RttyMode::Regulars => RttyMode::Messages,
                };
            }
            RttyCmd::Regulars => {
                if self.rtty_ui.mode == RttyMode::Regulars {
                    self.rtty_ui.mode = RttyMode::Messages;
                } else {
                    self.rtty_ui.mode = RttyMode::Regulars;
                    self.rtty_ui.part = RttyPart::List;
                    let (now, home) = (self.now_secs as i64, self.location);
                    if let Some(l) = self.rtty_log.as_mut() {
                        l.tick_regulars(now, home);
                    }
                }
            }
            RttyCmd::RegularsSort | RttyCmd::RegularsShow | RttyCmd::RegularsPeriod => {
                let now = self.now_secs as i64;
                if let Some(l) = self.rtty_log.as_mut() {
                    match cmd {
                        RttyCmd::RegularsSort => l.regulars_mut().next_sort(),
                        RttyCmd::RegularsShow => l.regulars_mut().next_show(),
                        _ => l.next_regulars_period(now),
                    }
                }
            }
            RttyCmd::PrevDay | RttyCmd::NextDay => {
                if let Some(l) = self.rtty_log.as_mut() {
                    l.step_day(if cmd == RttyCmd::PrevDay { -1 } else { 1 });
                    let (day, today) = l.day();
                    let n = l.len();
                    let msg = format!(
                        "{day}{}: {n} entr{}",
                        if today { " (today)" } else { "" },
                        if n == 1 { "y" } else { "ies" }
                    );
                    self.rtty_ui.mode = RttyMode::Messages;
                    self.rtty_ui.detail_top = self.rtty_detail_start();
                    self.rtty_notice(msg);
                }
            }
            RttyCmd::Clear => {
                if let Some(s) = self.rtty.as_mut() {
                    s.clear();
                }
                self.rtty_ui.back = 0;
            }
            RttyCmd::About => self.rtty_notice(about_text()),
            RttyCmd::SaveLive => {
                let n = self.rtty_log.as_mut().map_or(0, |l| l.save_live());
                // the screen is kept when nothing was saved (0.6.40-b)
                if n > 0 {
                    if let Some(s) = self.rtty.as_mut() {
                        s.clear();
                    }
                    self.rtty_ui.back = 0;
                }
                self.rtty_notice(if n == 0 {
                    "nothing new to save: the text is in the list already".into()
                } else {
                    "the live text is saved to the list".into()
                });
            }
        }
    }

    /// The Add pair prompt: the pair joins the list and the VFO takes it.
    pub fn rtty_prompt_confirm(&mut self, t: PromptTarget, text: &str) -> Result<(), String> {
        if t == PromptTarget::RttySave {
            let path = std::path::PathBuf::from(crate::app::expand_home(text.trim()));
            self.rtty_log
                .as_ref()
                .ok_or("no RTTY messages")?
                .save_selected(&path)?;
            self.rtty_notice(format!("saved to {}", path.display()));
            return Ok(());
        }
        if t != PromptTarget::RttyAddPair {
            return Ok(());
        }
        let p = Pair::parse(text).ok_or_else(|| {
            format!(
                "not a pair: \"{}\" (baud {:.0} to {:.0} / shift {:.0} to {:.0} Hz)",
                text.trim(),
                pairs::BAUD_RANGE.0,
                pairs::BAUD_RANGE.1,
                pairs::SHIFT_RANGE.0,
                pairs::SHIFT_RANGE.1
            )
        })?;
        pairs::add(p)?;
        self.rtty_set(rtype::PAIR, json!(p.name()));
        self.rtty_notice(format!("{} added to the list", p.name()));
        Ok(())
    }

    /// F2: in Live, the text so far in the RTTY recordings folder
    /// (`Dir:`); in Messages, the selected entry as a text file (asked
    /// where, as NAVTEX's; the day file has it already).
    fn rtty_save(&mut self) {
        if self.rtty_ui.mode == RttyMode::Messages {
            let Some(l) = self.rtty_log.as_ref() else {
                return;
            };
            match (l.selected(), l.default_save_path()) {
                (_, Some(p)) => {
                    self.prompt = Some(crate::ui::prompt::TextPrompt::new(
                        "Save entry as",
                        p.display().to_string(),
                    ));
                    self.prompt_target = Some(PromptTarget::RttySave);
                }
                (Some(_), None) => self.rtty_notice("being received: F2 when it ends".into()),
                (None, None) => self.rtty_notice("no entry selected".into()),
            }
            return;
        }
        let dir = std::path::PathBuf::from(crate::app::expand_home(self.active_rec_dir()));
        let (name, freq) = {
            let v = self.radio.active();
            (crate::vfo_app::file_safe(&v.name), v.frequency_hz)
        };
        let t = crate::record::naming::UtcDateTime::now();
        let stem = format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}-{name}-{freq}Hz-RTTY",
            t.year, t.month, t.day, t.hour, t.minute, t.second
        );
        let header = self.rtty_header();
        let Some(svc) = self.rtty.as_ref() else {
            return;
        };
        if svc.lines().iter().all(String::is_empty) {
            self.rtty_notice("nothing received yet".into());
            return;
        }
        let msg = match svc.save(&dir, &stem, &header) {
            Ok(p) => format!("saved {}", p.display()),
            Err(e) => format!("save failed: {e}"),
        };
        self.rtty_notice(msg);
    }

    /// The toggle state of a menu command (None: not a toggle).
    pub fn rtty_toggle_state(&self, cmd: RttyCmd) -> Option<bool> {
        let c = self.rtty_config();
        match cmd {
            RttyCmd::Reverse => Some(c.reverse),
            RttyCmd::Afc => Some(c.afc),
            RttyCmd::Uos => Some(c.uos),
            RttyCmd::Follow => Some(match self.rtty_ui.mode {
                RttyMode::Live => self.rtty_ui.back == 0,
                RttyMode::Messages => self.rtty_log.as_ref().is_some_and(Log::follow),
                RttyMode::Regulars => return None,
            }),
            _ => None,
        }
    }

    /// Keys for the open F9 menu. Returns whether the menu took the key.
    pub fn rtty_menu_key(&mut self, action: crate::ui::run::Action) -> bool {
        use crate::ui::run::Action;
        let Some((top, item)) = self.rtty_ui.menu else {
            return false;
        };
        let n = MENUS.len();
        let items = MENUS[top].1.len();
        match action {
            Action::Left => self.rtty_ui.menu = Some(((top + n - 1) % n, 0)),
            Action::Right => self.rtty_ui.menu = Some(((top + 1) % n, 0)),
            Action::Up => self.rtty_ui.menu = Some((top, (item + items - 1) % items)),
            Action::Down => self.rtty_ui.menu = Some((top, (item + 1) % items)),
            Action::Enter => self.rtty_command(MENUS[top].1[item].cmd),
            Action::Escape | Action::FKey(9) => self.rtty_ui.menu = None,
            Action::Quit => {
                self.rtty_ui.menu = None;
                self.request_quit();
            }
            _ => {}
        }
        true
    }

    /// Keys for the focused RTTY view: `v` Messages / Live, `p` / `n` the
    /// day, `c` clears the live text; in Messages Tab moves between the
    /// list and the text, and the arrows, PgUp / PgDn, Home / End move in
    /// the one with the keys; in Live they scroll the text.
    pub fn rtty_key(&mut self, action: crate::ui::run::Action) -> bool {
        use crate::ui::nav::NavKey;
        use crate::ui::run::Action;
        if self.rtty.is_none() {
            return false;
        }
        if action == Action::Char('r') {
            self.rtty_command(RttyCmd::Regulars);
            return true;
        }
        if self.rtty_ui.mode == RttyMode::Regulars && !matches!(action, Action::Char('v' | 'c')) {
            let cmd = match action {
                Action::Char('s') => Some(RttyCmd::RegularsSort),
                Action::Char('n') => Some(RttyCmd::RegularsShow),
                Action::Char('p') => Some(RttyCmd::RegularsPeriod),
                _ => None,
            };
            if let Some(cmd) = cmd {
                self.rtty_command(cmd);
                return true;
            }
            let page = self.rtty_ui.list_rows.get().max(2) as isize - 1;
            let Some(l) = self.rtty_log.as_mut() else {
                return false;
            };
            let book = l.regulars_mut();
            match action {
                Action::Up => book.move_by(-1),
                Action::Down => book.move_by(1),
                Action::PageUp => book.move_by(-page),
                Action::PageDown => book.move_by(page),
                Action::Home => book.first(),
                Action::End => book.last(),
                Action::Escape => book.clear_filters(),
                Action::Enter => {
                    // their messages: the entry they were last heard in
                    if let Some(t) = book.selected().map(|g| g.last) {
                        l.show_entry_at(t);
                        self.rtty_ui.mode = RttyMode::Messages;
                        self.rtty_ui.detail_top = 0;
                    }
                }
                _ => return false,
            }
            return true;
        }
        match action {
            Action::Char('v') => {
                self.rtty_command(RttyCmd::Mode);
                return true;
            }
            Action::Char('p') => {
                self.rtty_command(RttyCmd::PrevDay);
                return true;
            }
            Action::Char('n') => {
                self.rtty_command(RttyCmd::NextDay);
                return true;
            }
            Action::Char('c') => {
                self.rtty_command(RttyCmd::Clear);
                return true;
            }
            _ => {}
        }
        if self.rtty_ui.mode == RttyMode::Live {
            let rows = self.rtty_ui.rows.get().max(1);
            let page = (rows * 3 / 4).max(1);
            let max = self.rtty_ui.back_max.get();
            let back = self.rtty_ui.back;
            self.rtty_ui.back = match action {
                Action::Up => (back + 1).min(max),
                Action::Down => back.saturating_sub(1),
                Action::PageUp => (back + page).min(max),
                Action::PageDown => back.saturating_sub(page),
                Action::Home => max,
                Action::End => 0,
                _ => return false,
            };
            return true;
        }
        let ui = &mut self.rtty_ui;
        match (ui.part, action) {
            (RttyPart::List, Action::Nav(NavKey::Tab)) => ui.part = RttyPart::Detail,
            (RttyPart::Detail, Action::Nav(NavKey::BackTab)) => ui.part = RttyPart::List,
            // on from the text: the next module, the list again next time
            (RttyPart::Detail, Action::Nav(NavKey::Tab)) => {
                ui.part = RttyPart::List;
                return false;
            }
            (RttyPart::Detail, Action::Escape) => ui.part = RttyPart::List,
            (_, Action::Nav(_)) => return false,
            (RttyPart::List, Action::Up) => self.rtty_select_by(-1),
            (RttyPart::List, Action::Down) => self.rtty_select_by(1),
            (RttyPart::List, Action::PageUp | Action::PageDown) => {
                let page = self.rtty_ui.list_rows.get().max(2) as isize - 1;
                self.rtty_select_by(if action == Action::PageUp {
                    -page
                } else {
                    page
                });
            }
            (RttyPart::List, Action::Home) => self.rtty_select_by(isize::MIN / 2),
            (RttyPart::List, Action::End) => self.rtty_command(RttyCmd::Follow),
            (RttyPart::Detail, a) => {
                let page = (ui.detail_rows.get() * 3 / 4).max(1);
                let max = ui.detail_max.get();
                let top = ui.detail_top.min(max);
                ui.detail_top = match a {
                    Action::Up => top.saturating_sub(1),
                    Action::Down => (top + 1).min(max),
                    Action::PageUp => top.saturating_sub(page),
                    Action::PageDown => (top + page).min(max),
                    Action::Home => 0,
                    Action::End => usize::MAX,
                    _ => return false,
                };
            }
            _ => return false,
        }
        true
    }
}

/// The About notice (with the credits).
pub fn about_text() -> String {
    "RTTY: Baudot FSK, the receiver ported from fldigi (W1HKJ, DL1SMF; gMFSK OH2BNS), GPL v3 or later".into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::run::Action;

    fn rtty_state() -> AppState {
        let mut s = AppState::default();
        s.radio.set_type(RTTY);
        s.vfo_view_visible = true;
        s.sync_rtty(0);
        s
    }

    fn pair_of(s: &AppState) -> String {
        rtype::config(&s.radio.active().type_settings()).pair.name()
    }

    #[test]
    fn the_keys_move_the_settings() {
        let mut s = rtty_state();
        assert_eq!(pair_of(&s), "50/450");
        s.rtty_fkey(3);
        assert_eq!(pair_of(&s), "50/850", "the next built-in pair");
        s.rtty_command(RttyCmd::PrevPair);
        assert_eq!(pair_of(&s), "50/450");
        s.rtty_fkey(4);
        assert!(s.rtty_config().reverse);
        assert_eq!(s.rtty_ui.notice.as_ref().unwrap().0, "reverse");
        s.rtty_fkey(5);
        assert!(!s.rtty_config().afc);
        for _ in 0..3 {
            s.rtty_fkey(8);
        }
        assert_eq!(s.rtty_config().squelch_db, 8.0);
        s.rtty_fkey(9);
        assert!(s.rtty_menu_key(Action::Right));
        assert!(s.rtty_menu_key(Action::Down));
        assert!(s.rtty_menu_key(Action::Enter), "Modem: Previous pair");
        assert_eq!(pair_of(&s), "50/170");
        assert!(s.rtty_ui.menu.is_none());
    }

    #[test]
    fn a_bad_pair_is_refused_and_a_built_in_one_cannot_go() {
        let mut s = rtty_state();
        s.rtty_fkey(6);
        assert_eq!(s.prompt_target, Some(PromptTarget::RttyAddPair));
        let e = s
            .rtty_prompt_confirm(PromptTarget::RttyAddPair, "fast/wide")
            .unwrap_err();
        assert!(e.starts_with("not a pair"), "{e}");
        let e = s
            .rtty_prompt_confirm(PromptTarget::RttyAddPair, "75/850")
            .unwrap_err();
        assert_eq!(e, "75/850 is already in the list");
        s.rtty_command(RttyCmd::RemovePair);
        assert_eq!(s.rtty_ui.notice.as_ref().unwrap().0, "50/450 is built in");
    }

    #[test]
    fn text_comes_to_the_session_and_into_messages() {
        let dir = std::env::temp_dir().join(format!("shellsdr-rttyapp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = rtty_state();
        s.radio.active_mut_freq(7_646_000);
        let mut set = s.radio.active().type_settings();
        set.insert(rtype::MESSAGE_DIR.into(), json!(dir.display().to_string()));
        s.radio.set_active_type_settings(&set);
        let t0 = 1_796_018_400.0; // 2026-11-30T06:00:00Z
        s.sync_rtty(t0 as i64);
        assert_eq!(s.rtty_log.as_ref().unwrap().dir(), dir);
        let text = |t: &str| DataItem::RttyText {
            text: t.into(),
            afc_hz: 9.0,
            snr_db: 30.0,
            sync: true,
        };
        s.rtty_receive(vec![text("CQ CQ CQ DE DDK2 DDH7 DDK9 FREQUENCIES\n")], t0);
        s.rtty_receive(
            vec![text("ZCZC 388\nFQEW77 EDZW 300600\nWEATHER\nNNNN\n")],
            t0 + 5.0,
        );
        assert_eq!(s.rtty.as_ref().unwrap().lines().len(), 6, "the live text");
        let l = s.rtty_log.as_ref().unwrap();
        assert_eq!(l.len(), 2);
        assert_eq!(l.row(0).unwrap().title, "DE DDK2");
        let m = l.row(1).unwrap();
        assert_eq!((m.id.as_str(), m.complete), ("388", true));
        assert_eq!(l.selected(), Some(1));
        // F2 in Messages asks where to save the entry, as NAVTEX's
        s.rtty_fkey(2);
        assert_eq!(s.prompt_target, Some(PromptTarget::RttySave));
        let to = dir.join("shellsdr-rtty_20261130T060005Z_7646_388.txt");
        assert_eq!(
            s.prompt.as_ref().unwrap().input.text(),
            to.display().to_string()
        );
        s.rtty_prompt_confirm(PromptTarget::RttySave, &to.display().to_string())
            .unwrap();
        assert!(
            std::fs::read_to_string(&to)
                .unwrap()
                .contains("FQEW77 EDZW 300600")
        );
        std::fs::remove_file(&to).unwrap();
        // the list moves with the keys
        assert!(s.rtty_key(Action::Up));
        assert_eq!(s.rtty_log.as_ref().unwrap().selected(), Some(0));
        assert!(!s.rtty_log.as_ref().unwrap().follow());
        assert!(s.rtty_key(Action::Char('v')));
        assert_eq!(s.rtty_ui.mode, RttyMode::Live);
        // the Regulars: DDK2 by its call, DDH7 by its frequency
        s.rtty_log.as_mut().unwrap().flush();
        s.now_secs = t0 as u64 + 8;
        assert!(s.rtty_key(Action::Char('r')));
        assert_eq!(s.rtty_ui.mode, RttyMode::Regulars);
        s.rtty_log.as_mut().unwrap().regulars_mut().wait();
        let b = s.rtty_log.as_ref().unwrap().regulars();
        let mut calls: Vec<&str> = (0..b.len()).map(|i| b.row(i).unwrap().id()).collect();
        calls.sort();
        assert_eq!(calls, ["DDH7", "DDK2"]);
        assert!(s.rtty_key(Action::Char('s')), "s sorts here");
        assert!(s.rtty_key(Action::Home));
        let first = s
            .rtty_log
            .as_ref()
            .unwrap()
            .regulars()
            .selected()
            .unwrap()
            .last;
        let d = crate::ui::rtty_view::regular_detail_fields(s.rtty_log.as_ref().unwrap()).unwrap();
        assert!(
            d.iter().any(|(l, v)| l == "Hours" && v.ends_with("UTC")),
            "{d:?}"
        );
        {
            s.switch_work_tab();
            let mut term =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(150, 46)).unwrap();
            term.draw(|f| {
                crate::ui::render::render_with_hits(f, &s);
            })
            .unwrap();
            let b = term.backend().buffer().clone();
            let all: String = (0..46)
                .map(|y| {
                    (0..150)
                        .map(|x| b[(x, y)].symbol().to_string())
                        .collect::<String>()
                        + "\n"
                })
                .collect();
            if std::env::var("SHOW_DRAW").is_ok() {
                eprintln!("{all}");
            }
            assert!(
                all.contains("Regulars: 2 stations in 30 days")
                    || all.contains("Regulars: 1 station in 30 days"),
                "{all}"
            );
            assert!(all.contains("Regular details"), "{all}");
        }
        assert!(s.rtty_key(Action::Enter), "the entry last heard");
        assert_eq!(s.rtty_ui.mode, RttyMode::Messages);
        let l = s.rtty_log.as_ref().unwrap();
        assert_eq!(l.row(l.selected().unwrap()).unwrap().start, first);
        // another type: the session goes, the open text is closed
        s.rtty_receive(vec![text("RYRYRYRYRYRYRYRYRYRYRYRY\n")], t0 + 9.0);
        s.radio.set_type(crate::vfo::types::VOICE);
        s.sync_rtty(t0 as i64 + 10);
        assert!(s.rtty.is_none());
        assert!(s.rtty_log.is_none(), "no RTTY VFO left");
        let day = std::fs::read_to_string(dir.join("2026-11-30.ndjson")).unwrap();
        assert_eq!(day.lines().count(), 3);
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            1,
            "only the day file"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
