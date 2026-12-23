//! The status page in the app (spec 49.10): the Report's switch starts and
//! stops the server (`status::supervisor`); once a second the app hands it
//! the snapshot, the Report's new events, the spectrum and the theme.

use ratatui::style::Color;
use serde_json::{Value, json};

use crate::app::{AppState, RunState};
use crate::report::model::{Category, Level, keys};
use crate::status::FeedEvent;
use crate::status::supervisor::{Config, Phase};

/// Bins of the spectrum row sent to the page.
pub const SPECTRUM_BINS: usize = 256;
/// Events a newly started server gets at most (the newest of today).
const RESEND_EVENTS: usize = 3000;

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// A colour as `#RRGGBB` (the terminal's named colours as xterm's).
pub fn color_hex(c: Color) -> Option<String> {
    let (r, g, b) = match c {
        Color::Rgb(r, g, b) => (r, g, b),
        Color::Black => (0, 0, 0),
        Color::Red => (0xcd, 0, 0),
        Color::Green => (0, 0xcd, 0),
        Color::Yellow => (0xcd, 0xcd, 0),
        Color::Blue => (0, 0, 0xee),
        Color::Magenta => (0xcd, 0, 0xcd),
        Color::Cyan => (0, 0xcd, 0xcd),
        Color::Gray => (0xe5, 0xe5, 0xe5),
        Color::DarkGray => (0x7f, 0x7f, 0x7f),
        Color::LightRed => (0xff, 0, 0),
        Color::LightGreen => (0, 0xff, 0),
        Color::LightYellow => (0xff, 0xff, 0),
        Color::LightBlue => (0x5c, 0x5c, 0xff),
        Color::LightMagenta => (0xff, 0, 0xff),
        Color::LightCyan => (0, 0xff, 0xff),
        Color::White => (0xff, 0xff, 0xff),
        Color::Indexed(_) | Color::Reset => return None,
    };
    Some(format!("#{r:02X}{g:02X}{b:02X}"))
}

/// A spectrum frame reduced to `bins` (the peak of each group), in whole
/// dB.
pub fn reduce_spectrum(s: &[f32], bins: usize) -> Vec<i16> {
    if s.is_empty() || bins == 0 {
        return Vec::new();
    }
    let n = bins.min(s.len());
    (0..n)
        .map(|i| {
            let (a, b) = (
                i * s.len() / n,
                ((i + 1) * s.len() / n).max(i * s.len() / n + 1),
            );
            let peak = s[a..b].iter().copied().fold(f32::MIN, f32::max);
            peak.round().clamp(-300.0, 300.0) as i16
        })
        .collect()
}

/// The address of this machine on its network (the route out, nothing is
/// sent), for the page's link; None when there is no network.
fn lan_ip() -> Option<String> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_unspecified()).then(|| ip.to_string())
}

impl AppState {
    /// What the server is to do: None while the switch is off (or no
    /// Report is open, which names the profile).
    pub fn status_config(&self) -> Option<Config> {
        let c = &self.report_config;
        if !c.status_page {
            return None;
        }
        let r = self.report.as_ref()?;
        Some(Config {
            listen: crate::status::with_port(&c.status_listen),
            token: c.status_token.clone(),
            report_dir: r.files().dir.display().to_string(),
            profile: r.files().profile.clone(),
        })
    }

    /// Settings, `Status page`: on (a token is made when there is none)
    /// or off.
    pub fn status_toggle(&mut self) {
        let c = &mut self.report_config;
        c.status_page = !c.status_page;
        if c.status_page && c.status_token.trim().is_empty() {
            c.status_token = crate::status::new_token();
        }
        if let Some(r) = &mut self.report {
            r.config.status_page = c.status_page;
            r.config.status_token = c.status_token.clone();
        }
        self.status_tick();
    }

    /// The link to open on the phone (the token after `#`, which is not
    /// sent over the network by the browser).
    pub fn status_url(&self) -> String {
        let c = &self.report_config;
        let listen = crate::status::with_port(&c.status_listen);
        let (host, port) = listen
            .rsplit_once(':')
            .map_or((listen.as_str(), "7374"), |(h, p)| (h, p));
        let host = match host {
            "0.0.0.0" | "[::]" => lan_ip().unwrap_or_else(crate::remote::server::hostname),
            h => h.to_string(),
        };
        let token = if c.status_token.is_empty() {
            String::new()
        } else {
            format!("#t={}", c.status_token)
        };
        format!("http://{host}:{port}/{token}")
    }

    /// The server's state in words (the Report's panel and Settings).
    pub fn status_line(&self) -> (String, bool) {
        let c = &self.report_config;
        if !c.status_page {
            return ("off".into(), false);
        }
        let warn = c.status_token.is_empty() && crate::status::beyond_machine(&c.status_listen);
        let (text, problem) = match self.status_page.phase() {
            Phase::Off | Phase::Starting => ("starting".to_string(), false),
            Phase::Listening { clients: 0, .. } => ("waiting for a phone".to_string(), false),
            Phase::Listening { clients: 1, .. } => ("1 phone".to_string(), false),
            Phase::Listening { clients, .. } => (format!("{clients} phones"), false),
            Phase::Retrying(e) => (e.clone(), true),
            Phase::Stopped(e) => (format!("stopped: {e}"), true),
        };
        if warn {
            (format!("{text} (no token!)"), true)
        } else {
            (text, problem)
        }
    }

    /// Once a second (the Report's tick): follow the switch, then hand the
    /// running server what is new.
    pub fn status_tick(&mut self) {
        let want = self.status_config();
        self.status_page.set_config(want);
        self.status_page.tick(std::time::Instant::now());
        for (problem, text) in self.status_page.take_log() {
            let level = if problem { Level::Warning } else { Level::Info };
            self.report_event(level, Category::App, text, None);
        }
        if !self.status_page.running() {
            return;
        }
        let events = self.status_events(self.status_page.sent_seq());
        self.status_page.send_events(events);
        self.status_page.send_theme(self.status_theme());
        self.status_page.send_snapshot(self.status_snapshot());
        if self.run == RunState::Running && !self.spectrum.is_empty() {
            self.status_page.send_spectrum(
                reduce_spectrum(&self.spectrum, SPECTRUM_BINS),
                self.center_hz() as f64,
                self.spectrum_span_hz,
            );
        }
    }

    /// The Report's events after `seq`, for the feed (pictures only as
    /// files).
    pub fn status_events(&self, seq: u64) -> Vec<FeedEvent> {
        let Some(r) = &self.report else {
            return Vec::new();
        };
        let mut v: Vec<FeedEvent> = r
            .events_after(seq)
            .map(|(n, e)| FeedEvent {
                seq: n,
                time: e.time,
                level: crate::status::child::level_name(e.level).into(),
                cat: e.category.label().into(),
                text: e.text.clone(),
                file: e.file.clone().filter(|f| crate::status::is_picture(f)),
            })
            .collect();
        if v.len() > RESEND_EVENTS {
            v.drain(..v.len() - RESEND_EVENTS);
        }
        v
    }

    /// The running theme for the page (spec 49.5).
    pub fn status_theme(&self) -> Value {
        let t = self.theme();
        let wf: Vec<String> = t
            .waterfall
            .iter()
            .map(|(r, g, b)| format!("#{r:02X}{g:02X}{b:02X}"))
            .collect();
        json!({
            "name": t.name,
            "bg": color_hex(t.background).unwrap_or_else(|| "#101010".into()),
            "ui": {
                "text": color_hex(t.text),
                "dim": color_hex(t.dim),
                "accent": color_hex(t.accent),
                "border": color_hex(t.border),
                "border_focused": color_hex(t.border_focused),
                "field_idle": color_hex(t.field_idle),
                "field_selected": color_hex(t.field_selected),
                "editing_fg": color_hex(t.editing_fg),
                "editing_bg": color_hex(t.editing_bg),
                "off_note": color_hex(t.off_note),
            },
            "waterfall": wf,
        })
    }

    /// What ShellSDR is doing now (spec 49.4).
    pub fn status_snapshot(&self) -> Value {
        let now = now_unix();
        let offset = self
            .report
            .as_ref()
            .map_or(0, |r| r.clock(self.utc_offset_min).offset());
        let running = self.run == RunState::Running;
        json!({
            "now": now,
            "offset_min": offset,
            "host": crate::remote::server::hostname(),
            "version": crate::version::VERSION,
            "profile": self.report.as_ref().map(|r| r.files().profile.clone()),
            "theme": self.theme().name,
            "health": self.status_health(now, running),
            "center_hz": self.center_hz(),
            "span_hz": self.spectrum_span_hz,
            "vfos": self.status_vfos(running),
            "schedule": self.status_schedule(now, offset),
            "today": self.status_today(),
            "recent": self.status_recent(),
        })
    }

    /// Each decoder's last messages (0.5.14): `[{"cat", "items": [{"time",
    /// "khz", "text"}]}]`, newest first.
    fn status_recent(&self) -> Value {
        self.recent()
            .into_iter()
            .map(|(cat, items)| {
                let items: Vec<Value> = items
                    .into_iter()
                    .map(|m| json!({"time": m.utc, "khz": m.khz, "text": m.text}))
                    .collect();
                json!({"cat": cat, "items": items})
            })
            .collect()
    }

    fn status_health(&self, now: i64, running: bool) -> Value {
        use crate::report::health;
        use crate::source::model::SourceKind;
        let problem = self
            .report
            .as_ref()
            .and_then(|r| r.last_problem())
            .map(|e| {
                json!({
                    "time": e.time,
                    "level": crate::status::child::level_name(e.level),
                    "text": e.text,
                })
            });
        let kind = match self.source.kind {
            SourceKind::SoapySdr => "SoapySDR",
            SourceKind::File => "File",
            SourceKind::Network => "Network",
        };
        let (disk_free, days_left) = self.report_seen.disk.unzip();
        json!({
            "up_s": self.report.as_ref().map_or(0, |r| now - r.started),
            "source": self.source.source_label(),
            "kind": kind,
            "running": running,
            "source_s": self.report_seen.source_secs,
            "dsp": running.then_some(self.dsp_load),
            "drops": self.dsp_overflows,
            "temp_c": health::cpu_temp_c(),
            "throttled": health::throttled().and_then(health::throttle_text),
            "disk_free": disk_free,
            "days_left": days_left.flatten(),
            "clock": self.report_seen.clock_synced,
            "problem": problem,
        })
    }

    fn status_vfos(&self, running: bool) -> Value {
        let center = self.center_hz() as f64;
        let span = if self.spectrum_span_hz > 0.0 {
            self.spectrum_span_hz
        } else {
            self.display_span_hz()
        };
        let active = self.radio.active_index();
        let v: Vec<Value> = self
            .radio
            .vfos()
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let meter = if !running {
                    None
                } else if i == active {
                    self.dsc_ui.meter
                } else {
                    self.dsc_ui
                        .vfo_meters
                        .iter()
                        .find(|(n, _)| *n == v.name)
                        .map(|(_, m)| *m)
                };
                let mode = if v.vfo_type == crate::vfo::types::VOICE {
                    v.mode.label().to_string()
                } else if let Some(t) = v
                    .type_def()
                    .filter(|_| crate::vfo::types::plugin::lookup(&v.vfo_type).is_some())
                {
                    // a plugin type's own label (0.6.3-b)
                    t.mode_label(&v.type_settings())
                } else {
                    String::new()
                };
                let rds = self.rds_of(i);
                json!({
                    "n": i + 1,
                    "name": v.name,
                    "type": v.vfo_type,
                    "khz": v.frequency_hz as f64 / 1e3,
                    "mode": mode,
                    "enabled": v.enabled,
                    "active": i == active,
                    "recording": v.recording,
                    "muted": v.muted,
                    "in_span": (v.frequency_hz as f64 - center).abs() <= span / 2.0,
                    "level": meter.map(|m| m.level),
                    "decoding": meter.map(|m| m.decoding),
                    // a WFM station's RDS (0.6.7-b)
                    "ps": rds.as_ref().map(|r| r.0.clone()),
                    "song": rds.and_then(|r| r.1).map(|(a, t)| format!("{a} — {t}")),
                })
            })
            .collect();
        Value::Array(v)
    }

    fn status_schedule(&self, now: i64, offset_min: i32) -> Value {
        use crate::schedule::job::JobAction;
        let s = &self.schedule;
        let current = s.scheduler.current_jobs();
        let now_u = now.max(0) as u64;
        // today in the page's clock
        let off = i64::from(offset_min) * 60;
        let d0 = ((now + off).div_euclid(86_400) * 86_400 - off).max(0) as u64;
        let jobs: Vec<Value> = s
            .scheduler
            .jobs
            .iter()
            .map(|j| {
                let w = j.fire_window();
                let running = current.contains(&j.id);
                let end = running
                    .then(|| w.occurrence_at(now_u).map(|st| w.end_of(st)))
                    .flatten()
                    .filter(|_| j.records());
                // a switched-off group keeps its jobs off (spec 64)
                let on = s.scheduler.fires(j) || (j.enabled && !j.can_fire());
                let next = (s.scheduler.enabled && on)
                    .then(|| w.next_start_after(now_u))
                    .flatten();
                let mut today = Vec::new();
                let mut t = d0.saturating_sub(86_400 + 1);
                while let Some(st) = w.next_start_after(t) {
                    if st >= d0 + 86_400 {
                        break;
                    }
                    let en = w.end_of(st);
                    if en > d0 {
                        today.push([st, en]);
                    }
                    t = st;
                }
                let shown = j.window.shifted(offset_min);
                json!({
                    "id": j.id,
                    "name": j.name(),
                    "vfo": if j.is_own() { crate::schedule::job::OWN.to_string() } else { j.vfo.clone() },
                    "action": match j.action {
                        JobAction::Record => "Record",
                        JobAction::Tune => "Tune",
                        JobAction::Off => "Off",
                    },
                    "kind": j.kind_label(),
                    "khz": j.tuning.frequency_hz as f64 / 1e3,
                    "type": j.tuning.vfo_type,
                    "enabled": on,
                    "group": crate::schedule::group::group_of(j, &s.scheduler.groups).map(|g| g.name.clone()),
                    "repeat": j.repeat.label(),
                    "window": j.time_label(&shown),
                    "days": shown.days_label(),
                    "running": running,
                    "end": end,
                    "next": next,
                    "today": today,
                })
            })
            .collect();
        json!({
            "enabled": s.scheduler.enabled,
            "list": s.active_name(),
            "jobs": jobs,
        })
    }

    fn status_today(&self) -> Value {
        let Some(r) = &self.report else {
            return json!({"work": [], "warnings": 0, "errors": 0});
        };
        let day = r.doc().day(r.today_key());
        let work: Vec<String> = day
            .map(crate::ui::report_view::work_lines)
            .unwrap_or_default()
            .into_iter()
            .map(|l| l.trim_start().to_string())
            .collect();
        json!({
            "work": work,
            "warnings": day.map_or(0, |p| p.get(keys::WARNINGS)),
            "errors": day.map_or(0, |p| p.get(keys::ERRORS)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spectrum_keeps_each_groups_peak() {
        let s: Vec<f32> = (0..1024)
            .map(|i| if i == 700 { -10.0 } else { -90.4 })
            .collect();
        let r = reduce_spectrum(&s, 256);
        assert_eq!(r.len(), 256);
        assert_eq!(r[175], -10, "a narrow peak survives");
        assert_eq!(r[0], -90);
        assert_eq!(
            reduce_spectrum(&s[..100], 256).len(),
            100,
            "never more bins"
        );
    }

    #[test]
    fn colours_become_css() {
        assert_eq!(
            color_hex(Color::Rgb(255, 0, 16)).as_deref(),
            Some("#FF0010")
        );
        assert_eq!(color_hex(Color::Yellow).as_deref(), Some("#CDCD00"));
        assert_eq!(color_hex(Color::Reset), None);
    }

    fn app(name: &str) -> (AppState, std::path::PathBuf) {
        let d = std::env::temp_dir().join(format!("shellsdr-sapp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut s = AppState::with_mock_source();
        s.report_config.dir = d.to_string_lossy().into_owned();
        s.open_report(std::path::Path::new("/c/ShellSDR/radio.toml"));
        (s, d)
    }

    #[test]
    fn the_snapshot_tells_the_vfos_schedule_and_health() {
        let (s, d) = app("snap");
        let v = s.status_snapshot();
        assert_eq!(v["version"], crate::version::VERSION);
        assert_eq!(v["profile"], "radio");
        let vfos = v["vfos"].as_array().unwrap();
        assert_eq!(vfos[0]["name"], "Master");
        assert_eq!(vfos[0]["active"], true);
        assert_eq!(v["health"]["running"], false);
        assert!(v["schedule"]["jobs"].is_array());
        assert!(v["today"]["work"].is_array());
        let t = s.status_theme();
        assert!(t["ui"]["text"].as_str().unwrap().starts_with('#'));
        assert!(!t["waterfall"].as_array().unwrap().is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_switch_makes_a_token_and_the_feed_numbers_the_reports_events() {
        let (mut s, d) = app("switch");
        assert!(s.status_config().is_none());
        s.status_toggle();
        assert!(s.report_config.status_page);
        assert_eq!(s.report_config.status_token.len(), 12);
        let c = s.status_config().unwrap();
        assert_eq!(c.listen, "0.0.0.0:7374");
        assert_eq!(c.profile, "radio");
        assert!(s.status_url().ends_with(&format!(":7374/#t={}", c.token)));
        let all = s.status_events(0);
        assert!(all[0].text.starts_with("Started ShellSDR"), "{all:?}");
        let last = all.last().unwrap().seq;
        s.report_event(
            Level::Info,
            Category::Fax,
            "Picture done",
            Some("/x/a.png".into()),
        );
        s.report_event(
            Level::Info,
            Category::Rec,
            "Closed",
            Some("/x/a.wav".into()),
        );
        let new = s.status_events(last);
        assert_eq!(new.len(), 2);
        assert_eq!(new[0].seq, last + 1);
        assert_eq!(new[0].file.as_deref(), Some("/x/a.png"));
        assert_eq!(new[1].file, None, "a recording is not offered");
        // unit tests cannot start the server: it says so
        assert!(s.status_line().1, "{:?}", s.status_line());
        s.status_toggle();
        assert_eq!(s.status_line(), ("off".to_string(), false));
        std::fs::remove_dir_all(d).unwrap();
    }
}
