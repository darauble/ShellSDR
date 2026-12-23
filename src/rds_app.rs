//! RDS in the app (0.6.7-b, SPECIFICATION 65): each WFM VFO's logs by
//! frequency ([`RdsStore`]), the alarm (PTY 31: a notice, the Report, the
//! alert day file), the `.md` beside a native recording, and the keys of
//! the RDS window in the Voice view (drawn by `ui::vfo_view`).

use std::path::{Path, PathBuf};

use crate::app::{AppState, PromptTarget};
use crate::rds::log::{Alarm, RdsStore, stamp};
use crate::rds::{RdsEvent, RdsInfo, RdsReport};
use crate::report::model::{Category, Level};
use crate::ui::run::Action;
use crate::vfo::model::Mode;
use crate::vfo::types::DataItem;
use crate::vfo::types::voice::{VoiceSettings, rds_memory_mb};

/// Seconds a notice in the RDS window stays.
const NOTICE_SECS: u64 = 5;
/// Seconds between rewrites of a recording's `.md`.
const REC_WRITE_S: f64 = 5.0;
/// A WFM bookmark's PI (hex), from RDS when it was made.
pub const BOOKMARK_PI: &str = "rds_pi";
/// The Report counter of alarms heard.
pub const RDS_ALARMS: &str = "rds.alarms";
/// The Report counter of songs (RadioText Plus) heard.
pub const RDS_SONGS: &str = "rds.songs";

/// The RDS window's own state.
#[derive(Debug, Clone, Default)]
pub struct RdsUi {
    /// Rows scrolled back from the end (0: follow the newest).
    pub back: usize,
    /// The text searched with `/`, marked in the window.
    pub search: Option<String>,
    /// The AF tuned last by `a` (kHz).
    pub af_at: Option<u32>,
    pub notice: Option<(String, u64)>,
    /// What the window shows: the log, the scan's table, Regulars (`t`).
    pub pane: crate::rds_regulars_app::RdsPane,
}

/// The `.md` of a native recording: its own unlimited log, of what was
/// heard from its start to its end only (the window's log, saved with F2,
/// keeps everything).
#[derive(Debug, Clone)]
pub struct RdsRec {
    pub path: PathBuf,
    store: RdsStore,
    written: f64,
    dirty: bool,
}

/// The events that tell `info` from nothing (a log that starts now).
pub fn seed_events(info: &RdsInfo, t: f64) -> Vec<(f64, RdsEvent)> {
    let Some(pi) = info.pi else {
        return Vec::new();
    };
    let mut ev = vec![
        (t, RdsEvent::Pi(pi)),
        (t, RdsEvent::Pty(info.pty)),
        (t, RdsEvent::Tp(info.tp)),
    ];
    if !info.ps.is_empty() {
        ev.push((t, RdsEvent::Ps(info.ps.clone())));
    }
    if !info.af.is_empty() {
        ev.push((t, RdsEvent::Af(info.af.clone())));
    }
    if !info.rt.is_empty() {
        ev.push((t, RdsEvent::Rt(info.rt.clone())));
    }
    if let Some((artist, title)) = &info.song {
        ev.push((
            t,
            RdsEvent::Song {
                artist: artist.clone(),
                title: title.clone(),
            },
        ));
    }
    ev
}

impl RdsRec {
    /// Every frequency it heard: not the VFO's frequency at the moment,
    /// which a job's end or a retune may have moved before the recording
    /// is closed (0.6.15-b: the `.md` was overwritten with nothing).
    fn write(&mut self) -> std::io::Result<()> {
        let mut text = self.store.markdown_all().join("\n");
        if text.is_empty() {
            text = "(no RDS received yet)".into();
        }
        text.push('\n');
        std::fs::write(&self.path, text)?;
        self.dirty = false;
        Ok(())
    }
}

/// The `.md` path beside a recording.
pub fn md_path(wav: &Path) -> PathBuf {
    wav.with_extension("md")
}

/// The alert day file of `alarm` in `dir`: `rds-alerts/YYYY-MM-DD.md`
/// (local date).
pub fn alert_file(dir: &Path, alarm: &Alarm) -> PathBuf {
    let date = crate::dsc::time::local_date(alarm.t as i64, alarm.offset_min * 60);
    dir.join("rds-alerts").join(format!("{date}.md"))
}

/// Append `alarm` to its day file.
pub fn write_alert(dir: &Path, alarm: &Alarm) -> std::io::Result<PathBuf> {
    use std::io::Write;
    let path = alert_file(dir, alarm);
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)?;
    writeln!(f, "{}\n", alarm.line())?;
    Ok(path)
}

impl AppState {
    /// Whether the active VFO is a Voice VFO in WFM with RDS on.
    pub fn rds_on(&self) -> bool {
        let v = self.radio.active();
        v.is_voice() && v.mode == Mode::Wfm && VoiceSettings::from_settings(&v.type_settings()).rds
    }

    /// Whether the RDS window is on screen (it takes its keys first).
    pub fn rds_shown(&self) -> bool {
        self.voice_view_shown() && self.rds_on()
    }

    /// What the station on the active VFO says now.
    pub fn rds_now(&self) -> Option<&RdsInfo> {
        self.rds.now.as_ref()
    }

    /// RDS reports from the engine for the active VFO (`now`: UTC s).
    pub fn rds_receive(&mut self, items: Vec<DataItem>, now: f64) {
        let (freq, limit) = {
            let v = self.radio.active();
            (v.frequency_hz, rds_memory_mb(&v.type_settings()))
        };
        if self.rds.limit_mb() != limit {
            self.rds.set_limit_mb(limit);
        }
        for item in items {
            let DataItem::Rds(r) = item else { continue };
            let songs = r
                .events
                .iter()
                .filter(|e| matches!(e.1, RdsEvent::Song { .. }))
                .count();
            if songs > 0 {
                self.report_count(RDS_SONGS, songs as u64);
            }
            // a report from before a retune goes to its own frequency
            let at = if r.freq_hz != 0 { r.freq_hz } else { freq };
            let here = crate::rds::log::key_of(at) == crate::rds::log::key_of(freq);
            self.rds_day_note(at, &r, now);
            if here {
                self.rds.apply(freq, &r);
                if let Some(rec) = &mut self.rds_rec {
                    rec.store.apply(freq, &r);
                    rec.dirty |= !r.events.is_empty();
                }
            } else {
                self.rds.apply_elsewhere(at, &r);
                // a late report of a frequency the recording heard
                if let Some(rec) = &mut self.rds_rec
                    && rec.store.log(at).is_some()
                {
                    rec.store.apply_elsewhere(at, &r);
                    rec.dirty |= !r.events.is_empty();
                }
            }
        }
        for a in self.rds.take_alarms() {
            self.rds_alarm(a);
        }
        let write = self
            .rds_rec
            .as_ref()
            .is_some_and(|r| r.dirty && now - r.written >= REC_WRITE_S);
        if write && let Some(rec) = &mut self.rds_rec {
            rec.written = now;
            if let Err(e) = rec.write() {
                log::warn!("RDS log {}: {e}", rec.path.display());
            }
        }
        if self
            .rds_ui
            .notice
            .as_ref()
            .is_some_and(|(_, until)| self.now_secs >= *until)
        {
            self.rds_ui.notice = None;
        }
    }

    /// An alarm (PTY 31): the alert day file (also when not recording), a
    /// notice and the Report.
    fn rds_alarm(&mut self, a: Alarm) {
        let dir = PathBuf::from(crate::app::expand_home(self.recording_dir()));
        let file = match write_alert(&dir, &a) {
            Ok(p) => Some(p.display().to_string()),
            Err(e) => {
                log::warn!("RDS alert file: {e}");
                None
            }
        };
        let text = format!(
            "RDS ALARM (PTY 31) on {}: {} {}",
            crate::rds::log::mhz(a.freq_hz),
            if a.ps.is_empty() { "?" } else { &a.ps },
            a.text
        );
        self.report_event(Level::Warning, Category::Rds, text.clone(), file);
        self.report_count(RDS_ALARMS, 1);
        self.show_notice(text);
    }

    /// A native recording of the active VFO began, to `wav`: its `.md`
    /// starts with what the station says now.
    pub fn rds_record_start(&mut self, wav: &Path) {
        if !self.rds_on() {
            return;
        }
        let freq = self.radio.active().frequency_hz;
        let t = crate::rds::now_utc();
        let mut store = RdsStore::unlimited();
        if let Some(info) = &self.rds.now {
            store.apply(
                freq,
                &RdsReport {
                    info: info.clone(),
                    events: seed_events(info, t),
                    stereo: false,
                    freq_hz: 0,
                },
            );
        }
        let mut rec = RdsRec {
            path: md_path(wav),
            store,
            written: t,
            dirty: true,
        };
        if let Err(e) = rec.write() {
            log::warn!("RDS log {}: {e}", rec.path.display());
        }
        self.rds_rec = Some(rec);
    }

    /// The recording ended: its `.md` is written a last time.
    pub fn rds_record_stop(&mut self) {
        if let Some(mut rec) = self.rds_rec.take()
            && let Err(e) = rec.write()
        {
            log::warn!("RDS log {}: {e}", rec.path.display());
        }
    }

    pub fn rds_notice(&mut self, text: String) {
        self.rds_ui.notice = Some((text, self.now_secs + NOTICE_SECS));
    }

    /// The current frequency's log as Markdown lines.
    pub fn rds_lines(&self) -> Vec<String> {
        self.rds.markdown(self.radio.active().frequency_hz)
    }

    /// A key while the RDS window is shown; true when taken.
    pub fn rds_key(&mut self, action: Action) -> bool {
        // the FM band scan (0.6.8-b)
        match action {
            Action::Char('s') => {
                self.fm_scan_toggle(crate::rds::now_utc());
                return true;
            }
            Action::Char('t') => {
                self.rds_next_pane();
                return true;
            }
            _ => {}
        }
        use crate::rds_regulars_app::RdsPane;
        let pane = self.rds_ui.pane;
        match pane {
            RdsPane::Stations if self.fm_found.is_some() && self.fm_table_key(action) => {
                return true;
            }
            RdsPane::Regulars if self.rds_regs_key(action) => return true,
            _ => {}
        }
        match action {
            Action::Up => self.rds_ui.back = self.rds_ui.back.saturating_add(1),
            Action::Down => self.rds_ui.back = self.rds_ui.back.saturating_sub(1),
            Action::PageUp => self.rds_ui.back = self.rds_ui.back.saturating_add(10),
            Action::PageDown => self.rds_ui.back = self.rds_ui.back.saturating_sub(10),
            Action::Home => self.rds_ui.back = usize::MAX,
            Action::End => self.rds_ui.back = 0,
            Action::FKey(2) => self.rds_save_prompt(),
            Action::Find | Action::Char('/') => {
                self.prompt = Some(crate::ui::prompt::TextPrompt::new(
                    "Search the RDS logs",
                    self.rds_ui.search.clone().unwrap_or_default(),
                ));
                self.prompt_target = Some(PromptTarget::RdsSearch);
            }
            Action::Char('c') => self.rds_copy_song(),
            Action::Char('a') => self.rds_next_af(),
            _ => return false,
        }
        let n = self.rds_lines().len();
        self.rds_ui.back = self.rds_ui.back.min(n);
        true
    }

    /// F2: where to save the window's text.
    fn rds_save_prompt(&mut self) {
        if self.rds_lines().is_empty() {
            self.rds_notice("no RDS received here yet".into());
            return;
        }
        let dir = PathBuf::from(crate::app::expand_home(self.active_rec_dir()));
        let (name, freq) = {
            let v = self.radio.active();
            (crate::vfo_app::file_safe(&v.name), v.frequency_hz)
        };
        let t = crate::record::naming::UtcDateTime::now();
        let ps = self
            .rds
            .current()
            .and_then(|l| l.station_name())
            .map(|p| format!("-{}", crate::vfo_app::file_safe(&p)))
            .unwrap_or_default();
        let stem = format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}-{name}-{freq}Hz{ps}-RDS.md",
            t.year, t.month, t.day, t.hour, t.minute, t.second
        );
        self.prompt = Some(crate::ui::prompt::TextPrompt::new(
            "Save the RDS log as",
            dir.join(stem).display().to_string(),
        ));
        self.prompt_target = Some(PromptTarget::RdsSave);
    }

    /// A prompt of the RDS window confirmed.
    pub fn rds_prompt_confirm(&mut self, t: PromptTarget, text: &str) -> Result<(), String> {
        match t {
            PromptTarget::RdsSave => {
                let path = PathBuf::from(crate::app::expand_home(text.trim()));
                if let Some(p) = path.parent() {
                    std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
                }
                let mut body = self.rds_lines().join("\n");
                body.push('\n');
                std::fs::write(&path, body).map_err(|e| e.to_string())?;
                self.rds_notice(format!("saved {}", path.display()));
                Ok(())
            }
            PromptTarget::RdsSearch => {
                let q = text.trim().to_string();
                if q.is_empty() {
                    self.rds_ui.search = None;
                    return Ok(());
                }
                self.rds_search(&q);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// `/`: the frequency whose log has `q` (this one first, then the
    /// others by frequency); tunes there and scrolls to the line.
    pub fn rds_search(&mut self, q: &str) {
        let lower = q.to_lowercase();
        let here = self.radio.active().frequency_hz;
        let mut freqs: Vec<u64> = self.rds.logs().iter().map(|l| l.freq_hz()).collect();
        freqs.sort_unstable();
        let here_key = crate::rds::log::key_of(here);
        freqs.sort_by_key(|f| *f != here_key);
        for f in freqs {
            let lines = self.rds.markdown(f);
            let Some(i) = lines
                .iter()
                .rposition(|l| l.to_lowercase().contains(&lower))
            else {
                continue;
            };
            if f != here_key {
                self.tune_active_to(f);
            }
            self.rds_ui.search = Some(q.to_string());
            self.rds_ui.back = lines.len().saturating_sub(i + 1);
            self.rds_notice(format!("found on {}", crate::rds::log::mhz(f)));
            return;
        }
        self.rds_ui.search = Some(q.to_string());
        self.rds_notice(format!("\"{q}\" is in no RDS log"));
    }

    /// `c`: copy "Artist — Title" of the song playing.
    fn rds_copy_song(&mut self) {
        let song = self.rds.now.as_ref().and_then(|i| i.song.clone());
        let msg = match song {
            None => "no song named (RadioText Plus) now".to_string(),
            Some((a, t)) => match crate::dsc::service::copy_to_clipboard(&format!("{a} — {t}")) {
                Ok(tool) => format!("copied {a} — {t} ({tool})"),
                Err(e) => e,
            },
        };
        self.rds_notice(msg);
    }

    /// `a`: tune to the next alternative frequency of the station.
    fn rds_next_af(&mut self) {
        let Some(af) = self.rds.now.as_ref().map(|i| i.af.clone()) else {
            self.rds_notice("no alternative frequencies known".into());
            return;
        };
        let here = (self.radio.active().frequency_hz / 1000) as u32;
        let others: Vec<u32> = af.into_iter().filter(|k| k.abs_diff(here) > 25).collect();
        if others.is_empty() {
            self.rds_notice("no alternative frequencies known".into());
            return;
        }
        let next = self
            .rds_ui
            .af_at
            .and_then(|at| others.iter().find(|k| **k > at).copied())
            .unwrap_or(others[0]);
        self.rds_tune_af(next);
    }

    /// Tune the VFO to an alternative frequency (kHz).
    pub fn rds_tune_af(&mut self, khz: u32) {
        self.rds_ui.af_at = Some(khz);
        self.rds_ui.back = 0;
        self.tune_active_to(u64::from(khz) * 1000);
        self.rds_notice(format!(
            "tuned to the AF {:.1} MHz",
            f64::from(khz) / 1000.0
        ));
    }

    /// A WFM bookmark's name and PI from RDS (0.6.7-b): the PS of the
    /// station on the frequency, if known.
    pub fn rds_bookmark_name(&self) -> Option<(String, Option<u16>)> {
        if !self.rds_on() {
            return None;
        }
        let info = self.rds.now.as_ref()?;
        let name = self
            .rds
            .current()
            .and_then(|l| l.station_name())
            .or_else(|| (!info.ps.trim().is_empty()).then(|| info.ps.trim().to_string()))?;
        Some((name, info.pi))
    }

    /// The `.md` of the recording, if one is being written.
    pub fn rds_rec_path(&self) -> Option<&Path> {
        self.rds_rec.as_ref().map(|r| r.path.as_path())
    }

    /// The station clock's difference from ours (s), when known.
    pub fn rds_clock_diff(&self) -> Option<i64> {
        let (utc, _, at) = self.rds.now.as_ref()?.ct?;
        Some(utc - at.round() as i64)
    }

    /// The RDS line's text of `stamp` (for the window's details).
    pub fn rds_stamp(t: f64) -> String {
        stamp(t, crate::schedule::window::local_offset_min(t as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rds::RdsEvent;

    fn wfm() -> AppState {
        let mut s = AppState::default();
        s.radio.set_mode(Mode::Wfm);
        s.tune_active_to(102_600_000);
        s.vfo_view_visible = true;
        s
    }

    fn rep(events: Vec<(f64, RdsEvent)>, info: RdsInfo) -> DataItem {
        DataItem::Rds(Box::new(RdsReport {
            info,
            events,
            stereo: true,
            freq_hz: 0,
        }))
    }

    /// 0.6.15-b: a scheduled recording's job ended and the VFO went
    /// elsewhere before the recording was closed: its `.md` kept what was
    /// heard while it ran (it was overwritten with "no RDS received yet"),
    /// and only that; the window's log keeps everything.
    #[test]
    fn a_recording_md_keeps_its_own_time_after_the_vfo_moves() {
        let dir = std::env::temp_dir().join(format!("rds-app-move-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = wfm();
        let info = RdsInfo {
            pi: Some(0xC222),
            ps: "LRT".into(),
            ..RdsInfo::default()
        };
        let t = 1_797_000_000.0;
        s.rds_receive(
            vec![rep(
                vec![
                    (t, RdsEvent::Pi(0xC222)),
                    (t + 1.0, RdsEvent::Rt("Before the recording".into())),
                ],
                info.clone(),
            )],
            t + 1.0,
        );
        let wav = dir.join("rec.wav");
        s.rds_record_start(&wav);
        s.rds_receive(
            vec![rep(
                vec![(t + 60.0, RdsEvent::Rt("During the recording".into()))],
                info.clone(),
            )],
            t + 60.0,
        );
        // the job ends: the VFO is tuned elsewhere, then the recording stops
        s.tune_active_to(100_000_000);
        s.rds_record_stop();
        let md = std::fs::read_to_string(dir.join("rec.md")).unwrap();
        assert!(md.contains("During the recording"), "{md}");
        assert!(!md.contains("Before the recording"), "{md}");
        assert!(!md.contains("no RDS received yet"), "{md}");
        // the window's log of 102.6 has both
        let all = s.rds.markdown(102_600_000).join("\n");
        assert!(all.contains("Before the recording") && all.contains("During the recording"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_fill_the_log_and_a_recording_gets_its_md() {
        let dir = std::env::temp_dir().join(format!("rds-app-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = wfm();
        assert!(s.rds_on() && s.rds_shown());
        let info = RdsInfo {
            pi: Some(0x5201),
            ps: "LRT".into(),
            pty: 1,
            rt: "Žinios".into(),
            ..RdsInfo::default()
        };
        let t = 1_797_000_000.0;
        s.rds_receive(
            vec![rep(
                vec![
                    (t, RdsEvent::Pi(0x5201)),
                    (t + 1.0, RdsEvent::Ps("LRT".into())),
                ],
                info.clone(),
            )],
            t + 1.0,
        );
        assert_eq!(s.rds_now().and_then(|i| i.pi), Some(0x5201));
        assert_eq!(s.rds_bookmark_name(), Some(("LRT".into(), Some(0x5201))));
        let wav = dir.join("rec.wav");
        s.rds_record_start(&wav);
        assert_eq!(s.rds_rec_path(), Some(dir.join("rec.md").as_path()));
        s.rds_receive(
            vec![rep(
                vec![(t + 9.0, RdsEvent::Rt("Kitas tekstas".into()))],
                info,
            )],
            t + 9.0,
        );
        s.rds_record_stop();
        let md = std::fs::read_to_string(dir.join("rec.md")).unwrap();
        assert!(
            md.starts_with("# LRT\n\n## 102.6 MHz\nPI 5201 · News"),
            "{md}"
        );
        assert!(
            md.contains(" Žinios\n") && md.contains(" Kitas tekstas\n"),
            "{md}"
        );
        // the window shows the same
        assert!(s.rds_lines().iter().any(|l| l.ends_with("Kitas tekstas")));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_alarm_goes_to_the_day_file_and_a_notice() {
        let dir = std::env::temp_dir().join(format!("rds-alarm-{}", std::process::id()));
        let mut s = wfm();
        s.rec_dir = dir.display().to_string();
        let info = RdsInfo {
            pi: Some(0x5201),
            rt: "Evacuate".into(),
            ..RdsInfo::default()
        };
        let t = 1_797_000_000.0;
        s.rds_receive(
            vec![rep(
                vec![(t, RdsEvent::Pi(0x5201)), (t + 2.0, RdsEvent::Pty(31))],
                info,
            )],
            t + 2.0,
        );
        assert!(s.popup.is_some(), "a notice");
        let files: Vec<_> = std::fs::read_dir(dir.join("rds-alerts")).unwrap().collect();
        assert_eq!(files.len(), 1);
        let text = std::fs::read_to_string(files[0].as_ref().unwrap().path()).unwrap();
        assert!(
            text.contains("ALARM (PTY 31)") && text.contains("Evacuate"),
            "{text}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn keys_scroll_search_and_step_the_afs() {
        let mut s = wfm();
        let t = 1_797_000_000.0;
        let info = RdsInfo {
            pi: Some(0x5201),
            af: vec![99_100, 102_600, 103_800],
            ..RdsInfo::default()
        };
        s.rds_receive(
            vec![rep(
                vec![
                    (t, RdsEvent::Pi(0x5201)),
                    (t + 1.0, RdsEvent::Rt("Labas".into())),
                ],
                info,
            )],
            t,
        );
        assert!(s.rds_key(Action::Up));
        assert_eq!(s.rds_ui.back, 1);
        s.rds_key(Action::End);
        assert_eq!(s.rds_ui.back, 0);
        s.rds_key(Action::Char('a'));
        assert_eq!(s.radio.active().frequency_hz, 99_100_000);
        s.rds.now = Some(RdsInfo {
            af: vec![99_100, 102_600, 103_800],
            ..RdsInfo::default()
        });
        s.rds_key(Action::Char('a'));
        assert_eq!(s.radio.active().frequency_hz, 102_600_000);
        // search finds the text on 102.6 from elsewhere
        s.tune_active_to(95_000_000);
        s.rds_search("labas");
        assert_eq!(s.radio.active().frequency_hz, 102_600_000);
        assert_eq!(s.rds_ui.search.as_deref(), Some("labas"));
        assert!(!s.rds_key(Action::Char('x')));
    }
}
