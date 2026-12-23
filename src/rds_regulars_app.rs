//! The RDS day file and the FM Regulars in the app (0.6.9-b, SPECIFICATION
//! 65.8): every station identified is written to `<recordings>/rds/`, and
//! the RDS window's third view (`t`) lists the stations heard day after
//! day, a row per station code and frequency.

use crate::app::AppState;
use crate::rds::RdsReport;
use crate::rds::day::{self, DayLine};
use crate::regulars::Regular;
use crate::ui::run::Action;

/// What the RDS window shows (`t` cycles).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RdsPane {
    #[default]
    Log,
    /// The FM scan's station table.
    Stations,
    Regulars,
}

/// A button of the RDS window (6.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RdsButton {
    Help,
    /// The next view (log → stations → Regulars).
    View,
    Scan,
    Save,
    Search,
    CopySong,
    NextAf,
    Tune,
    Bookmark,
    Sort,
    Show,
    Period,
}

/// Who a regular is: its names, most heard first.
pub fn regular_who(g: &Regular) -> String {
    let names: Vec<String> = g
        .tags_of("name:")
        .into_iter()
        .take(3)
        .map(|(n, _)| n)
        .collect();
    names.join(" / ")
}

impl AppState {
    /// A click on a button of the RDS window: the key it stands for.
    pub fn rds_button(&mut self, b: RdsButton) {
        let a = match b {
            RdsButton::Help => {
                self.toggle_help();
                return;
            }
            RdsButton::View => {
                self.rds_next_pane();
                return;
            }
            RdsButton::Scan => Action::Char('s'),
            RdsButton::Save => Action::FKey(2),
            RdsButton::Search => Action::Char('/'),
            RdsButton::CopySong => Action::Char('c'),
            RdsButton::NextAf => Action::Char('a'),
            RdsButton::Tune => Action::Enter,
            RdsButton::Bookmark => Action::Char('b'),
            RdsButton::Sort => Action::Char('o'),
            RdsButton::Show => Action::Char('n'),
            RdsButton::Period => Action::Char('p'),
        };
        self.rds_key(a);
    }

    /// The RDS window's function keys for the view shown (as the decoder
    /// views have them, spec 14.6): number, label, what it does.
    pub fn rds_fkeys(&self) -> Vec<(u8, &'static str, RdsButton)> {
        use RdsButton as B;
        let scan = if self.fm_scanning() { "Stop" } else { "Scan" };
        let mut v = vec![
            (1, "Help", B::Help),
            (2, "Save", B::Save),
            (3, "View", B::View),
            (4, scan, B::Scan),
        ];
        match self.rds_ui.pane {
            RdsPane::Log => v.extend([
                (5, "Copy", B::CopySong),
                (6, "NextAF", B::NextAf),
                (7, "Search", B::Search),
            ]),
            RdsPane::Stations => v.extend([(5, "Tune", B::Tune), (6, "Bookm", B::Bookmark)]),
            RdsPane::Regulars => {
                v.retain(|k| k.0 != 2);
                v.extend([
                    (5, "Tune", B::Tune),
                    (6, "Sort", B::Sort),
                    (7, "Show", B::Show),
                    (8, "Period", B::Period),
                ]);
            }
        }
        v
    }

    /// A function key while the RDS window is on screen.
    pub fn rds_fkey(&mut self, n: u8) {
        if !self.rds_shown() {
            return;
        }
        if let Some((_, _, b)) = self.rds_fkeys().into_iter().find(|k| k.0 == n) {
            self.rds_button(b);
        }
    }

    /// The folder of the RDS day files.
    pub fn rds_day_dir(&self) -> std::path::PathBuf {
        day::dir_of(&std::path::PathBuf::from(crate::app::expand_home(
            self.active_rec_dir(),
        )))
    }

    /// Write the station of a report heard at `freq_hz` to the day file
    /// when due.
    pub(crate) fn rds_day_note(&mut self, freq_hz: u64, r: &RdsReport, now: f64) {
        let i = &r.info;
        let (Some(pi), ps) = (i.pi, i.ps.trim()) else {
            return;
        };
        if ps.is_empty() || !i.synced || !self.rds_seen.due(pi, freq_hz, ps, now) {
            return;
        }
        let utc = now as i64;
        let off = crate::dsc::time::offset_at(&crate::dsc::time::TimeZone::system(), utc);
        let line = DayLine {
            v: 1,
            mode: day::SERVICE.into(),
            utc: crate::dsc::time::iso_utc(utc),
            off,
            khz: freq_hz as f64 / 1000.0,
            pi: format!("{pi:04X}"),
            ps: ps.to_string(),
            pty: i.pty,
            ecc: i.ecc.map(|e| format!("{e:02X}")).unwrap_or_default(),
            q: i.quality,
            how: if self.fm_scanning() { "scan" } else { "listen" }.into(),
        };
        if let Err(e) = day::append(&self.rds_day_dir(), &line, utc) {
            log::warn!("RDS day file: {e}");
        }
    }

    /// `t`: the log → the station table (when there is one) → Regulars.
    pub(crate) fn rds_next_pane(&mut self) {
        self.rds_ui.pane = match self.rds_ui.pane {
            RdsPane::Log if self.fm_found.is_some() => RdsPane::Stations,
            RdsPane::Log | RdsPane::Stations => RdsPane::Regulars,
            RdsPane::Regulars => RdsPane::Log,
        };
        if self.rds_ui.pane == RdsPane::Regulars {
            self.rds_regs_tick(crate::rds::now_utc());
        }
    }

    /// Count again while Regulars is shown (from the event loop).
    pub fn rds_regs_tick(&mut self, now: f64) {
        if self.rds_ui.pane != RdsPane::Regulars || !self.rds_shown() {
            return;
        }
        let now = now as i64;
        let tz = crate::dsc::time::TimeZone::system();
        let today = crate::dsc::time::local_date(now, crate::dsc::time::offset_at(&tz, now));
        let dir = self.rds_day_dir();
        self.rds_regs.poll();
        self.rds_regs.keep_fresh(&dir, &today, now);
    }

    /// Keys of the Regulars view; true when taken.
    pub(crate) fn rds_regs_key(&mut self, action: Action) -> bool {
        let b = &mut self.rds_regs;
        match action {
            Action::Up => b.move_by(-1),
            Action::Down => b.move_by(1),
            Action::PageUp => b.move_by(-10),
            Action::PageDown => b.move_by(10),
            Action::Home => b.first(),
            Action::End => b.last(),
            Action::Char('o') => b.next_sort(),
            Action::Char('n') => b.next_show(),
            Action::Char('p') => {
                let now = crate::rds::now_utc() as i64;
                let tz = crate::dsc::time::TimeZone::system();
                let today =
                    crate::dsc::time::local_date(now, crate::dsc::time::offset_at(&tz, now));
                let dir = self.rds_day_dir();
                self.rds_regs.next_period(&dir, &today, now);
            }
            Action::Enter => {
                let khz = self
                    .rds_regs
                    .selected()
                    .and_then(|g| g.khz.keys().next().and_then(|k| k.parse::<f64>().ok()));
                if let Some(khz) = khz {
                    self.tune_active_to((khz * 1000.0).round() as u64);
                }
            }
            _ => return false,
        }
        true
    }

    /// The detail of the selected regular.
    pub fn rds_regs_detail(&self) -> Option<Vec<(String, String)>> {
        use crate::ui::regulars_view::counted;
        crate::ui::regulars_view::detail_fields(
            &self.rds_regs,
            "PI/MHz",
            &regular_who,
            &|g| {
                let mut f = vec![
                    ("Names".to_string(), counted(g, "name:", 6)),
                    ("Types".to_string(), counted(g, "type:", 4)),
                    ("ECC".to_string(), counted(g, "ecc:", 2)),
                    ("Heard by".to_string(), counted(g, "how:", 2)),
                ];
                f.retain(|(_, v)| !v.is_empty());
                f
            },
            &crate::dsc::time::TimeZone::system(),
        )
    }
}

#[cfg(test)]
mod tests {
    use crate::app::AppState;
    use crate::rds::{RdsEvent, RdsInfo, RdsReport};
    use crate::vfo::model::Mode;
    use crate::vfo::types::DataItem;

    #[test]
    fn a_station_heard_is_written_and_counted_as_a_regular() {
        let mut s = AppState::with_mock_source();
        s.radio.set_mode(Mode::Wfm);
        s.vfo_view_visible = true;
        let dir = std::env::temp_dir().join(format!("shellsdr-rds-regs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        s.rec_dir = dir.display().to_string();
        s.tune_active_to(102_600_000);
        let t = crate::rds::now_utc();
        for k in 0..3 {
            let info = RdsInfo {
                pi: Some(0x5201),
                ps: "LRT".into(),
                synced: true,
                quality: 0.9,
                ..RdsInfo::default()
            };
            s.rds_receive(
                vec![DataItem::Rds(Box::new(RdsReport {
                    info,
                    events: vec![(t, RdsEvent::Pi(0x5201))],
                    stereo: false,
                    freq_hz: 102_600_000,
                }))],
                t + f64::from(k),
            );
        }
        let files: Vec<_> = std::fs::read_dir(dir.join("rds"))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(files.len(), 1);
        let text = std::fs::read_to_string(files[0].path()).unwrap();
        assert_eq!(text.lines().count(), 1, "once in 10 minutes: {text}");
        // t: log → Regulars (no scan yet)
        s.rds_key(crate::ui::run::Action::Char('t'));
        assert_eq!(s.rds_ui.pane, super::RdsPane::Regulars);
        s.rds_regs.wait();
        let g = s.rds_regs.selected().expect("a regular");
        assert_eq!(g.key, "5201/102.6");
        assert_eq!(super::regular_who(g), "LRT");
        assert!(
            s.rds_regs_detail()
                .unwrap()
                .iter()
                .any(|(k, v)| k == "Names" && v == "LRT (1)")
        );
        s.tune_active_to(99_000_000);
        s.rds_key(crate::ui::run::Action::Enter);
        assert_eq!(s.radio.active().frequency_hz, 102_600_000);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
