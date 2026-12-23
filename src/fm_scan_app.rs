//! The FM band scan in the app (0.6.8-b, SPECIFICATION 65.7): piece by
//! piece of the band, the source center moves there, the spectrum shows
//! the stations, the VFO dwells on each until its RDS name is in; then the
//! VFO and the center go back. The table is shown in the RDS window.

use crate::app::{AppState, PromptTarget};
use crate::rds::scan::{BandPlan, Found, markdown, pieces, stations};
use crate::source::model::SourceKind;
use crate::vfo::types::voice::scan_settings;

/// Seconds for the spectrum to show a new center.
const SETTLE_S: f64 = 1.5;
const SETTLE_NET_S: f64 = 3.0;
/// A dwell ends when the name is in, but not before this (s).
const MIN_DWELL_S: f64 = 2.0;
/// No RDS blocks after this: no RDS here (s).
const NO_RDS_S: f64 = 3.0;
/// Seconds without a spectrum before the scan gives up.
const NO_SPECTRUM_S: f64 = 8.0;

#[derive(Debug, Clone, PartialEq)]
enum Phase {
    /// Waiting for the spectrum at piece `piece`.
    Settle { until: f64 },
    /// On station `at` of the queue since `since`.
    Dwell { at: usize, since: f64 },
}

/// A scan going on.
#[derive(Debug, Clone)]
pub struct FmScan {
    grid: Vec<u64>,
    pieces: Vec<u64>,
    piece: usize,
    phase: Phase,
    /// The stations of this piece: (Hz, dB over the noise).
    queue: Vec<(u64, f32)>,
    dwell_s: f64,
    threshold: f32,
    /// Where the VFO and the center were.
    home: (u64, u64),
    /// The center cannot move (a file): one piece.
    fixed: bool,
}

/// The table of the last scan (kept after it ends).
#[derive(Debug, Clone, Default)]
pub struct ScanResult {
    pub band: String,
    pub started: (f64, i32),
    pub found: Vec<Found>,
    /// The selected row.
    pub sel: usize,
}

impl ScanResult {
    pub fn markdown(&self) -> Vec<String> {
        markdown(&self.band, self.started, &self.found)
    }
}

impl AppState {
    /// Whether a scan is going on.
    pub fn fm_scanning(&self) -> bool {
        self.fm_scan.is_some()
    }

    /// The scan's progress for the window's title.
    pub fn fm_scan_progress(&self) -> Option<String> {
        let s = self.fm_scan.as_ref()?;
        let n = self.fm_found.as_ref().map_or(0, |r| r.found.len());
        let what = match &s.phase {
            Phase::Settle { .. } => "looking".to_string(),
            Phase::Dwell { at, .. } => s
                .queue
                .get(*at)
                .map(|q| format!("{} MHz", crate::rds::scan::mhz_short(q.0)))
                .unwrap_or_default(),
        };
        Some(format!(
            "Scanning {}/{} · {what} · {n} found (s stops)",
            s.piece + 1,
            s.pieces.len()
        ))
    }

    /// `s`: start a scan, or stop the one going on (back where it was).
    pub fn fm_scan_toggle(&mut self, now: f64) {
        if self.fm_scan.is_some() {
            self.fm_scan_finish("scan stopped");
            return;
        }
        if !self.rds_on() {
            return;
        }
        if self.run != crate::app::RunState::Running {
            self.rds_notice("start the receiver to scan".into());
            return;
        }
        let st = scan_settings(&self.radio.active().type_settings());
        let plan: BandPlan = st.plan;
        let grid = plan.grid();
        let span = self.display_span_hz();
        let center = self.center_hz();
        let fixed = self.source.kind == SourceKind::File;
        let pieces = if fixed {
            vec![center]
        } else {
            pieces(&grid, span)
        };
        if grid.is_empty() || pieces.is_empty() || span <= 0.0 {
            self.rds_notice("nothing to scan".into());
            return;
        }
        let home = (self.radio.active().frequency_hz, center);
        let offset = crate::schedule::window::local_offset_min(now as u64);
        self.fm_found = Some(ScanResult {
            band: plan.label(),
            started: (now, offset),
            found: Vec::new(),
            sel: 0,
        });
        self.rds_ui.pane = crate::rds_regulars_app::RdsPane::Stations;
        if !fixed {
            self.set_center_to(pieces[0]);
        }
        self.fm_scan = Some(FmScan {
            grid,
            pieces,
            piece: 0,
            phase: Phase::Settle {
                until: now + self.fm_settle_s(),
            },
            queue: Vec::new(),
            dwell_s: st.dwell_s,
            threshold: st.threshold_db,
            home,
            fixed,
        });
    }

    fn fm_settle_s(&self) -> f64 {
        if self.source.kind == SourceKind::Network {
            SETTLE_NET_S
        } else {
            SETTLE_S
        }
    }

    /// The scan ends: the VFO and the center go back.
    fn fm_scan_finish(&mut self, why: &str) {
        let Some(s) = self.fm_scan.take() else { return };
        if !s.fixed {
            self.set_center_to(s.home.1);
        }
        self.radio.active_mut_freq(s.home.0);
        let n = self.fm_found.as_ref().map_or(0, |r| r.found.len());
        self.rds_notice(format!("{why}: {n} stations"));
    }

    /// The scan's step, from the event loop (`now`: UTC s).
    pub fn fm_scan_tick(&mut self, now: f64) {
        let Some(scan) = self.fm_scan.as_ref() else {
            return;
        };
        if !self.rds_on() || self.run != crate::app::RunState::Running {
            self.fm_scan_finish("scan stopped");
            return;
        }
        match scan.phase.clone() {
            Phase::Settle { until } => {
                if now < until {
                    return;
                }
                if self.spectrum.is_empty() {
                    if now > until + NO_SPECTRUM_S {
                        self.fm_scan_finish("no spectrum (is it on?), scan stopped");
                    }
                    return;
                }
                let (center, span) = (self.center_hz(), self.display_span_hz());
                let found: Vec<(u64, f32)> = {
                    let known = self
                        .fm_found
                        .as_ref()
                        .map(|r| r.found.as_slice())
                        .unwrap_or(&[]);
                    stations(
                        &self.spectrum,
                        center,
                        span,
                        &scan.grid,
                        scan.threshold,
                        scan.fixed,
                    )
                    .into_iter()
                    .filter(|(f, _)| !known.iter().any(|k| k.freq_hz == *f))
                    .collect()
                };
                if found.is_empty() {
                    self.fm_next_piece(now);
                    return;
                }
                let first = found[0].0;
                if let Some(s) = self.fm_scan.as_mut() {
                    s.queue = found;
                    s.phase = Phase::Dwell { at: 0, since: now };
                }
                self.fm_tune(first);
            }
            Phase::Dwell { at, since } => {
                let el = now - since;
                let info = self.rds.now.clone();
                let named = info
                    .as_ref()
                    .is_some_and(|i| i.pi.is_some() && !i.ps.trim().is_empty());
                let none = info.as_ref().is_none_or(|i| !i.synced && i.pi.is_none());
                if !(el >= scan.dwell_s || (el >= MIN_DWELL_S && named) || (el >= NO_RDS_S && none))
                {
                    return;
                }
                let (freq, level) = scan.queue[at];
                let name = self
                    .rds
                    .log(freq)
                    .and_then(|l| l.station_name())
                    .or_else(|| info.as_ref().map(|i| i.ps.trim().to_string()))
                    .unwrap_or_default();
                let stereo = self
                    .view
                    .as_ref()
                    .and_then(|v| v.pilot)
                    .is_some_and(|p| p.locked);
                let i = info.unwrap_or_default();
                let row = Found {
                    freq_hz: freq,
                    level_db: level,
                    pi: i.pi,
                    name,
                    pty: i.pty,
                    quality: i.quality,
                    stereo,
                    rt: i.rt,
                    t: now,
                    off: crate::schedule::window::local_offset_min(now as u64),
                };
                if let Some(r) = self.fm_found.as_mut() {
                    r.found.push(row);
                    r.found.sort_by_key(|f| f.freq_hz);
                }
                let next = scan.queue.get(at + 1).map(|q| q.0);
                match next {
                    Some(f) => {
                        if let Some(s) = self.fm_scan.as_mut() {
                            s.phase = Phase::Dwell {
                                at: at + 1,
                                since: now,
                            };
                        }
                        self.fm_tune(f);
                    }
                    None => self.fm_next_piece(now),
                }
            }
        }
    }

    fn fm_tune(&mut self, hz: u64) {
        self.rds.now = None;
        self.radio.active_mut_freq(hz);
    }

    fn fm_next_piece(&mut self, now: f64) {
        let settle = self.fm_settle_s();
        let Some(s) = self.fm_scan.as_mut() else {
            return;
        };
        s.piece += 1;
        s.queue.clear();
        if s.piece >= s.pieces.len() {
            self.fm_scan_finish("scan done");
            return;
        }
        let c = s.pieces[s.piece];
        s.phase = Phase::Settle {
            until: now + settle,
        };
        self.set_center_to(c);
    }

    /// Keys of the station table; true when taken.
    pub fn fm_table_key(&mut self, action: crate::ui::run::Action) -> bool {
        use crate::ui::run::Action;
        let Some(r) = self.fm_found.as_mut() else {
            return false;
        };
        let n = r.found.len();
        match action {
            Action::Up => r.sel = r.sel.saturating_sub(1),
            Action::Down => r.sel = (r.sel + 1).min(n.saturating_sub(1)),
            Action::PageUp => r.sel = r.sel.saturating_sub(10),
            Action::PageDown => r.sel = (r.sel + 10).min(n.saturating_sub(1)),
            Action::Home => r.sel = 0,
            Action::End => r.sel = n.saturating_sub(1),
            Action::Enter => {
                if let Some(f) = r.found.get(r.sel).map(|f| f.freq_hz) {
                    if self.fm_scan.is_some() {
                        self.fm_scan_finish("scan stopped");
                    }
                    self.tune_active_to(f);
                }
            }
            Action::Char('b') => {
                if let Some(f) = r.found.get(r.sel).map(|f| f.freq_hz) {
                    if self.fm_scan.is_some() {
                        self.fm_scan_finish("scan stopped");
                    }
                    self.tune_active_to(f);
                    self.quick_add_bookmark();
                    self.rds_notice("bookmarked".into());
                }
            }
            Action::FKey(2) => {
                let dir = std::path::PathBuf::from(crate::app::expand_home(self.active_rec_dir()));
                let t = crate::record::naming::UtcDateTime::now();
                let name = format!(
                    "{:04}{:02}{:02}-{:02}{:02}{:02}-FM-scan.md",
                    t.year, t.month, t.day, t.hour, t.minute, t.second
                );
                self.prompt = Some(crate::ui::prompt::TextPrompt::new(
                    "Save the station table as",
                    dir.join(name).display().to_string(),
                ));
                self.prompt_target = Some(PromptTarget::RdsScanSave);
            }
            _ => return false,
        }
        true
    }

    /// Save the table (the prompt confirmed).
    pub fn fm_scan_save(&mut self, path: &str) -> Result<(), String> {
        let Some(r) = self.fm_found.as_ref() else {
            return Err("no scan yet".into());
        };
        let path = std::path::PathBuf::from(crate::app::expand_home(path.trim()));
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        let mut body = r.markdown().join("\n");
        body.push('\n');
        std::fs::write(&path, body).map_err(|e| e.to_string())?;
        self.rds_notice(format!("saved {}", path.display()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rds::{RdsEvent, RdsInfo, RdsReport};
    use crate::vfo::model::Mode;
    use crate::vfo::types::DataItem;

    fn wfm() -> AppState {
        let mut s = AppState::with_mock_source();
        s.radio.set_mode(Mode::Wfm);
        s.vfo_view_visible = true;
        s.run = crate::app::RunState::Running;
        s
    }

    /// A frame of the span with stations at `at` (Hz).
    fn frame(s: &AppState, at: &[u64]) -> Vec<f32> {
        let (c, span, n) = (s.center_hz() as f64, s.display_span_hz(), 4096usize);
        (0..n)
            .map(|i| {
                let hz = c + (i as f64 / n as f64 - 0.5) * span;
                if at.iter().any(|f| (hz - *f as f64).abs() < 75_000.0) {
                    -50.0
                } else {
                    -100.0
                }
            })
            .collect()
    }

    fn rds(s: &mut AppState, pi: u16, ps: &str, t: f64) {
        let freq = s.radio.active().frequency_hz;
        let info = RdsInfo {
            pi: Some(pi),
            ps: ps.into(),
            synced: true,
            quality: 1.0,
            ..RdsInfo::default()
        };
        s.rds_receive(
            vec![DataItem::Rds(Box::new(RdsReport {
                info,
                events: vec![(t, RdsEvent::Pi(pi)), (t, RdsEvent::Ps(ps.into()))],
                stereo: false,
                freq_hz: freq,
            }))],
            t,
        );
    }

    #[test]
    fn a_scan_finds_the_stations_dwells_and_goes_back() {
        let mut s = wfm();
        let center = 100_000_000;
        s.set_center_to(center);
        s.tune_active_to(center);
        let span = s.display_span_hz();
        assert!(span >= 1_000_000.0, "{span}");
        let (a, b) = (center - 300_000, center + 200_000);
        let t = 1_797_000_000.0;
        s.fm_scan_toggle(t);
        assert!(s.fm_scanning());
        let piece = s.center_hz();
        // the piece covering a and b, if this span has several: set the
        // frame of whatever center it moved to
        s.spectrum = frame(&s, &[a, b]);
        s.fm_scan_tick(t + 2.0);
        let first = s.radio.active().frequency_hz;
        assert!(
            first == a || first == b || s.fm_found.as_ref().unwrap().found.is_empty(),
            "{first} at {piece}"
        );
        // walk the scan to its end, giving each station its name
        let mut now = t + 2.0;
        for _ in 0..10_000 {
            if !s.fm_scanning() {
                break;
            }
            now += 0.5;
            let f = s.radio.active().frequency_hz;
            if f == a {
                rds(&mut s, 0x5201, "LRT", now);
            } else if f == b {
                rds(&mut s, 0x6203, "XYZ", now);
            }
            s.spectrum = frame(&s, &[a, b]);
            s.fm_scan_tick(now);
        }
        assert!(!s.fm_scanning(), "ends");
        let r = s.fm_found.as_ref().unwrap();
        let got: Vec<(u64, Option<u16>, &str)> = r
            .found
            .iter()
            .map(|f| (f.freq_hz, f.pi, f.name.as_str()))
            .collect();
        assert_eq!(got, [(a, Some(0x5201), "LRT"), (b, Some(0x6203), "XYZ")]);
        assert_eq!(s.radio.active().frequency_hz, center, "back home");
        assert_eq!(s.center_hz(), center);
        let md = r.markdown();
        assert!(md[6].starts_with("| 99.7 | LRT | 5201 |"), "{md:#?}");
        // Enter tunes to the selected one
        assert!(s.fm_table_key(crate::ui::run::Action::Down));
        s.fm_table_key(crate::ui::run::Action::Enter);
        assert_eq!(s.radio.active().frequency_hz, b);
    }

    #[test]
    fn s_stops_a_scan_and_a_late_report_keeps_to_its_frequency() {
        let mut s = wfm();
        s.set_center_to(100_000_000);
        s.tune_active_to(100_000_000);
        let t = 1_797_000_000.0;
        s.fm_scan_toggle(t);
        s.fm_scan_toggle(t + 1.0);
        assert!(!s.fm_scanning());
        assert_eq!(s.radio.active().frequency_hz, 100_000_000);
        // a report from 99.7 arrives while the VFO is at 100.0
        let info = RdsInfo {
            pi: Some(0x5201),
            ..RdsInfo::default()
        };
        s.rds_receive(
            vec![DataItem::Rds(Box::new(RdsReport {
                info,
                events: vec![(t, RdsEvent::Pi(0x5201))],
                stereo: false,
                freq_hz: 99_700_000,
            }))],
            t + 2.0,
        );
        assert!(s.rds.log(99_700_000).is_some());
        assert!(s.rds.log(100_000_000).is_none());
        assert!(s.rds_now().is_none(), "not this frequency's");
    }
}
