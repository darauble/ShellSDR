//! The WSJT type's side of the app (spec 71): the service follows the WSJT
//! VFOs (started with the first, stopped with the last), what their
//! processors decode is stamped with where it came from and recorded, and
//! the view's keys. The watch list and the bell are the first WSJT VFO's
//! settings (`watch`, `sound`; not the processor's, so they never rebuild
//! it).

use crate::app::{AppState, PromptTarget};
use crate::dsc::record::TimeSource;
use crate::ui::run::Action;
use crate::vfo::types::{DataItem, WSJT};
use crate::wsjt::service::{Origin, Prefs, Tab, WsjtService};

/// What the view's keys do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WsjtCmd {
    Help,
    NextTab,
    Watch,
    Filter,
    Follow,
    CqOnly,
    WatchedOnly,
    Sound,
    /// The watch list in a prompt.
    EditWatch,
    /// Regulars: the next sort, all / new / gone, the next period.
    RegularsSort,
    RegularsShow,
    RegularsPeriod,
}

/// The function keys.
/// The extended-telemetry field lists' folder in the profile folder.
fn ext_dir(config: Option<&std::path::Path>) -> std::path::PathBuf {
    config
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|| std::path::PathBuf::from(crate::app::expand_home("~/.config/ShellSDR")))
        .join("wsjt-extended")
}

pub const FKEYS: [(u8, WsjtCmd); 5] = [
    (1, WsjtCmd::Help),
    (3, WsjtCmd::NextTab),
    (4, WsjtCmd::Watch),
    (7, WsjtCmd::Filter),
    (8, WsjtCmd::Follow),
];

/// A function key's label.
pub fn fkey_label(cmd: WsjtCmd, svc: Option<&WsjtService>) -> String {
    match cmd {
        WsjtCmd::Help => "Help".into(),
        WsjtCmd::NextTab => "View".into(),
        WsjtCmd::RegularsSort => "Sort".into(),
        WsjtCmd::RegularsShow => "Show".into(),
        WsjtCmd::RegularsPeriod => "Period".into(),
        WsjtCmd::Watch => {
            if svc.is_some_and(|s| s.tab == Tab::Balloons) {
                "Balloons".into()
            } else {
                "Watch".into()
            }
        }
        WsjtCmd::Filter => match svc.and_then(|s| s.filter) {
            Some(f) => f.name().into(),
            None => "Modes".into(),
        },
        WsjtCmd::Follow => {
            if svc.is_some_and(|s| s.follow) {
                "Hold".into()
            } else {
                "Follow".into()
            }
        }
        WsjtCmd::CqOnly => "CQ".into(),
        WsjtCmd::WatchedOnly => "Watched".into(),
        WsjtCmd::Sound => "Sound".into(),
        WsjtCmd::EditWatch => "Watch list".into(),
    }
}

impl AppState {
    /// Whether the active VFO is of the WSJT type.
    pub fn wsjt_active(&self) -> bool {
        self.radio.active().vfo_type == WSJT
    }

    pub fn wsjt_view_shown(&self) -> bool {
        self.wsjt_active() && self.vfo_view_visible
    }

    /// The messages folder of the WSJT VFOs: the Messages setting, else the
    /// recordings folder of WSJT (`Dir:`) as it is, no subfolder.
    fn wsjt_dir(&self, settings: &crate::vfo::types::Settings) -> std::path::PathBuf {
        let rec = std::path::PathBuf::from(crate::app::expand_home(self.rec_dir_of(WSJT)));
        crate::vfo::types::wsjt::message_dir(settings, &rec)
    }

    /// The flights' extended-telemetry field lists (71.19):
    /// `<profile folder>/wsjt-extended/<CALL>.json` (`.vendor.json`).
    fn wsjt_ext_dir(&self) -> std::path::PathBuf {
        ext_dir(self.plugins.config_dir.as_deref())
    }

    /// Keep the service in step with the WSJT VFOs: start it when one is,
    /// stop it when none is, follow the folder, the preferences and the
    /// location.
    pub fn sync_wsjt(&mut self, now: i64) {
        let Some(settings) = self.type_vfo(WSJT).map(|v| v.type_settings()) else {
            if let Some(mut s) = self.wsjt.take() {
                self.report_wsjt_counts(s.take_reported());
            }
            return;
        };
        let dir = self.wsjt_dir(&settings);
        let prefs = Prefs::from_settings(&settings);
        let loc = self.location;
        let names: Vec<String> = self
            .radio
            .vfos()
            .iter()
            .filter(|v| v.vfo_type == WSJT)
            .map(|v| v.name.clone())
            .collect();
        match &mut self.wsjt {
            None => {
                let mut s = WsjtService::new(dir, crate::dsc_app::local_tz(), loc, prefs, now);
                s.load_ext_fields(&self.wsjt_ext_dir());
                self.wsjt = Some(s);
            }
            Some(s) => {
                if s.dir() != dir {
                    s.set_dir(dir, now);
                }
                if s.prefs() != &prefs {
                    s.set_prefs(prefs);
                    // a new flight may come with its field list
                    let d = ext_dir(self.plugins.config_dir.as_deref());
                    s.load_ext_fields(&d);
                }
                if s.location() != loc {
                    s.set_location(loc);
                }
                s.keep_status(&names);
                s.tick(now);
            }
        }
        let shown = self.wsjt_view_shown();
        if let Some(s) = self.wsjt.as_mut()
            && shown
            && s.tab == Tab::Regulars
        {
            s.tick_regulars(now);
        }
    }

    /// Decodes and states from the engine, for the VFO now active
    /// (`receive_vfo_data` makes the sending VFO the active one). `now` is
    /// the wall clock (UTC s).
    pub fn wsjt_receive(&mut self, items: Vec<DataItem>, now: f64) {
        if items.is_empty() {
            return;
        }
        if self.wsjt.is_none() {
            self.sync_wsjt(now as i64);
        }
        let vfo = self.radio.active().name.clone();
        let file = self.dsc_file_time();
        let origin = Origin {
            vfo: vfo.clone(),
            time_source: file.as_ref().map_or(TimeSource::Wallclock, |f| f.1),
            file: file.as_ref().map(|f| f.2.clone()),
        };
        let clock = file.as_ref().map_or(now, |f| f.0);
        let Some(svc) = self.wsjt.as_mut() else {
            return;
        };
        for item in items {
            match item {
                DataItem::WsjtDone(d) => {
                    // no clock in the receiver: the slot just ended
                    let fallback = (clock - d.dial.sub.period_s()).floor() as i64;
                    svc.accept(&d, &origin, fallback);
                }
                DataItem::WsjtStatus(st) => svc.set_status(&vfo, *st),
                _ => {}
            }
        }
    }

    /// Whether to ring the bell (a watched call heard with the sound on).
    pub fn wsjt_take_bell(&mut self) -> bool {
        self.wsjt.as_mut().is_some_and(WsjtService::take_bell)
    }

    /// Write the preferences to the first WSJT VFO's settings.
    fn wsjt_save_prefs(&mut self) {
        let Some(prefs) = self.wsjt.as_ref().map(|s| s.prefs().clone()) else {
            return;
        };
        let Some(i) = self.radio.vfos().iter().position(|v| v.vfo_type == WSJT) else {
            return;
        };
        self.with_vfo(i, |s| {
            let mut st = s.radio.active().type_settings();
            prefs.write_to(&mut st);
            s.radio.set_active_type_settings(&st);
        });
    }

    pub fn wsjt_command(&mut self, cmd: WsjtCmd) {
        if cmd == WsjtCmd::Help {
            self.toggle_help();
            return;
        }
        let balloons = self.wsjt.as_ref().is_some_and(|s| s.tab == Tab::Balloons);
        if cmd == WsjtCmd::EditWatch || (cmd == WsjtCmd::Watch && balloons) {
            let Some(s) = self.wsjt.as_ref() else {
                return;
            };
            if cmd == WsjtCmd::EditWatch {
                let text = s.prefs().watch.join(", ");
                self.wsjt_prompt(PromptTarget::WsjtWatch, "Watch list (calls)", text);
            } else {
                let text = s.balloons_text();
                self.wsjt_prompt(
                    PromptTarget::WsjtBalloons,
                    "Balloons followed (CALL U4B CHANNEL, CALL Zachtek)",
                    text,
                );
            }
            return;
        }
        let now = now_s();
        let Some(s) = self.wsjt.as_mut() else {
            return;
        };
        match cmd {
            WsjtCmd::Help => {}
            WsjtCmd::NextTab => {
                s.tab = s.tab.next();
                if s.tab == Tab::Regulars {
                    s.tick_regulars(now);
                }
            }
            WsjtCmd::RegularsSort => s.regulars_mut().next_sort(),
            WsjtCmd::RegularsShow => s.regulars_mut().next_show(),
            WsjtCmd::RegularsPeriod => s.next_regulars_period(now),
            WsjtCmd::EditWatch => {}
            WsjtCmd::Watch => {
                if let Some(c) = s.selected_call() {
                    s.toggle_watch(&c);
                    self.wsjt_save_prefs();
                }
            }
            WsjtCmd::Filter => s.next_filter(),
            WsjtCmd::Follow => {
                s.follow = !s.follow;
                if s.follow {
                    s.last();
                }
            }
            WsjtCmd::CqOnly => {
                s.cq_only = !s.cq_only;
                s.clamp();
            }
            WsjtCmd::WatchedOnly => {
                s.watched_only = !s.watched_only;
                s.clamp();
            }
            WsjtCmd::Sound => {
                let mut p = s.prefs().clone();
                p.sound = !p.sound;
                s.set_prefs(p);
                self.wsjt_save_prefs();
            }
        }
    }

    /// A function key (only for the WSJT view).
    pub fn wsjt_fkey(&mut self, n: u8) {
        if !self.wsjt_view_shown() {
            return;
        }
        if let Some((_, cmd)) = FKEYS.iter().find(|(k, _)| *k == n) {
            self.wsjt_command(*cmd);
        }
    }

    /// A key for the view; whether it took it.
    pub fn wsjt_key(&mut self, action: Action) -> bool {
        if let Action::Char(c) = action {
            let cmd = match c {
                'm' => WsjtCmd::Filter,
                'c' => WsjtCmd::CqOnly,
                'w' => WsjtCmd::WatchedOnly,
                'b' => WsjtCmd::Sound,
                'f' => WsjtCmd::Follow,
                'v' => WsjtCmd::NextTab,
                'e' => WsjtCmd::EditWatch,
                's' if self.wsjt_tab() == Some(Tab::Regulars) => WsjtCmd::RegularsSort,
                'n' if self.wsjt_tab() == Some(Tab::Regulars) => WsjtCmd::RegularsShow,
                'p' if self.wsjt_tab() == Some(Tab::Regulars) => WsjtCmd::RegularsPeriod,
                _ => return false,
            };
            self.wsjt_command(cmd);
            return true;
        }
        let Some(s) = self.wsjt.as_mut() else {
            return false;
        };
        match action {
            Action::Enter if s.tab == Tab::Regulars => return s.open_regular(now_s()),
            Action::Escape if s.call_only.is_some() => return s.close_call(now_s()),
            _ => {}
        }
        let page = s.rows.get().max(1) as isize;
        let delta = match action {
            Action::Up => -1,
            Action::Down => 1,
            Action::PageUp => -page,
            Action::PageDown => page,
            Action::Home => isize::MIN / 2,
            Action::End => isize::MAX / 2,
            _ => return false,
        };
        s.move_sel(delta);
        true
    }

    fn wsjt_tab(&self) -> Option<Tab> {
        self.wsjt.as_ref().map(|s| s.tab)
    }

    /// A click on a tab.
    pub fn wsjt_click_tab(&mut self, i: u8) {
        let now = now_s();
        if let (Some(s), Some(t)) = (self.wsjt.as_mut(), Tab::ALL.get(i as usize)) {
            s.tab = *t;
            if s.tab == Tab::Regulars {
                s.tick_regulars(now);
            }
        }
    }

    /// A click on a list row (an index into the rows shown).
    pub fn wsjt_click_row(&mut self, row: usize) {
        self.nav.focus = crate::ui::nav::Focus::WorkArea;
        let Some(s) = self.wsjt.as_mut() else {
            return;
        };
        match s.tab {
            Tab::Decodes => {
                let n = s.shown().len();
                s.sel = row.min(n.saturating_sub(1));
                s.follow = s.sel + 1 == n;
            }
            Tab::Stations => s.st_sel = row,
            Tab::Balloons => s.b_sel = row,
            Tab::Regulars => s.regulars_mut().select_row(row),
            Tab::Channels => {}
        }
    }

    fn wsjt_prompt(&mut self, target: PromptTarget, title: &str, value: String) {
        self.prompt = Some(crate::ui::prompt::TextPrompt::new(title, value));
        self.prompt_target = Some(target);
    }

    /// ENTER on a WSJT prompt: apply it, or say why not (the prompt stays).
    pub(crate) fn wsjt_prompt_confirm(
        &mut self,
        target: PromptTarget,
        text: &str,
    ) -> Result<(), String> {
        let Some(svc) = self.wsjt.as_mut() else {
            return Err("not a WSJT VFO".into());
        };
        let mut prefs = svc.prefs().clone();
        match target {
            PromptTarget::WsjtBalloons => {
                prefs.balloons = crate::wsjt::service::parse_balloons(text)?
            }
            PromptTarget::WsjtWatch => prefs.watch = crate::wsjt::service::parse_calls(text),
            _ => return Ok(()),
        }
        svc.set_prefs(prefs);
        self.wsjt_save_prefs();
        Ok(())
    }
}

pub use crate::wsjt::service::{regular_detail_fields, regular_who};

/// The wall clock (UTC s).
fn now_s() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}
