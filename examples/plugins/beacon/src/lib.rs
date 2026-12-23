//! `BEACON`: an example ShellSDR plugin (SPECIFICATION.md 47.13), a
//! decoder in the spirit of the built-in ones. Its DSP half finds carrier
//! bursts in one channel at the VFO (power over the noise floor); its
//! service writes each burst as a record (ShellSDR keeps the day files and
//! the list), counts them for the Report, and watches frequencies: a burst
//! on a watched one raises a banner, the bell and a desktop notification.
//!
//! It shows every part of the interface a decoder uses: the plan, frames
//! from the proc to the service, records, the view (tabs, status, banner,
//! F-keys, menus, letters), commands and effects (a notice, a prompt, a
//! tune), and the type's own preferences file.
//!
//! Build: `cargo build --release --manifest-path examples/plugins/Cargo.toml`
//! and copy `target/release/libbeacon.so` to `~/.local/lib/shellsdr/plugins/`.
//!
//! Licence: GPL-3.0-or-later, as ShellSDR.

use shellsdr_plugin::serde_json::{self, Value, json};
use shellsdr_plugin::view::Level;
use std::collections::BTreeMap;

use shellsdr_plugin::{
    Banner, Block, ChannelState, ChannelWant, Column, Command, Complex32, DecoderMeter, Describe,
    Effect, Facts, Frame, FrameKind, Grant, Host, LogLevel, Marker, Menu, MenuItem, Meters, Native,
    PictureFormat, Plan, PlotDecl, PlotSource, Plugin, Proc, RecordLayout, Row, Rows, Service,
    Settings, Tab, TabKind, Tuning, VfoInfo, View, Viewport, export_plugin,
};

pub const THRESHOLD: &str = "threshold";
pub const BANDWIDTH: &str = "bandwidth";
pub const MIN_MS: &str = "min_ms";
/// The channel's rate.
pub const RATE: f64 = 8000.0;
/// The power is measured over windows of this many seconds.
const WINDOW_S: f64 = 0.01;
/// Windows above (below) the threshold before a burst starts (ends).
const HOLD: usize = 3;

fn num(s: &Settings, key: &str, default: f64, lo: f64, hi: f64) -> f64 {
    s.get(key)
        .and_then(Value::as_f64)
        .unwrap_or(default)
        .clamp(lo, hi)
}

pub fn threshold(s: &Settings) -> f64 {
    num(s, THRESHOLD, 10.0, 3.0, 30.0)
}

pub fn bandwidth(s: &Settings) -> f64 {
    num(s, BANDWIDTH, 2400.0, 200.0, 3000.0)
}

pub fn min_ms(s: &Settings) -> f64 {
    num(s, MIN_MS, 50.0, 20.0, 5000.0)
}

/// The type.
pub struct Beacon;

impl Plugin for Beacon {
    const ID: &'static str = "BEACON";
    type Proc = BeaconProc;
    type Service = BeaconService;

    fn describe() -> Describe {
        Describe {
            stereo: false,
            name: "Beacon (example: carrier bursts)".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            author: "ShellSDR".into(),
            url: String::new(),
            schema: vec![
                json!({"key": THRESHOLD, "label": "Threshold", "kind": "integer", "default": 10,
                       "min": 3, "max": 30, "step": 1, "unit": "dB", "bookmark": true}),
                json!({"key": BANDWIDTH, "label": "Bandwidth", "kind": "integer", "default": 2400,
                       "min": 200, "max": 3000, "step": 100, "unit": "Hz", "bookmark": true}),
                json!({"key": MIN_MS, "label": "Shortest", "kind": "integer", "default": 50,
                       "min": 20, "max": 5000, "step": 10, "unit": "ms"}),
            ],
            native: Native::Records,
            token: "beacon".into(),
            plays_audio: None,
            help: vec![
                ("w".into(), "Watch / unwatch the burst's frequency".into()),
                ("a".into(), "Acknowledge the watch alert".into()),
                ("t".into(), "Tune to the selected burst".into()),
            ],
            records: Some(RecordLayout {
                columns: vec![
                    Column::new("utc", "Time", 8),
                    Column::new("khz", "kHz", 9).right(),
                    Column::new("vfo", "VFO", 8),
                    Column::new("dur_s", "Dur s", 6).right(),
                    Column::new("snr", "SNR", 5).right(),
                    Column::new("offset_hz", "Offset", 7).right(),
                ],
                detail: vec![
                    ("utc".into(), "Time".into()),
                    ("khz".into(), "Frequency".into()),
                    ("vfo".into(), "VFO".into()),
                    ("dur_s".into(), "Duration".into()),
                    ("snr".into(), "SNR dB".into()),
                    ("level_db".into(), "Level dB".into()),
                    ("offset_hz".into(), "Offset Hz".into()),
                    ("watched".into(), "Watched".into()),
                ],
                filters: vec!["vfo".into(), "khz".into()],
            }),
            plots: vec![
                PlotDecl {
                    id: "chan".into(),
                    title: "Channel (ShellSDR's view; click: a mark)".into(),
                    source: PlotSource::Channel,
                    ..PlotDecl::default()
                },
                PlotDecl {
                    id: "spec".into(),
                    title: "Channel 0..8 kHz (the plugin's own rows)".into(),
                    source: PlotSource::Plugin,
                    span: RATE,
                    db: None,
                },
            ],
        }
    }

    fn facts(s: &Settings) -> Facts {
        let bw = bandwidth(s);
        Facts {
            bandwidth_hz: bw,
            snap_hz: 100,
            mode_label: "BEACON".into(),
            summary: format!("BEACON {bw:.0} Hz"),
            min_baseband_hz: RATE,
            native_always_on: true,
        }
    }

    fn plan(s: &Settings, at: &Tuning) -> Plan {
        let mut c = ChannelWant::new("b", at.vfo_hz, RATE, bandwidth(s));
        c.min_rate_hz = 6000.0;
        c.max_rate_hz = 16_000.0;
        Plan {
            stereo: false,
            channels: vec![c],
            wideband: false,
            audio: false,
        }
    }

    fn create_proc(s: &Settings, grant: &Grant) -> Result<BeaconProc, String> {
        let c = grant
            .channels
            .first()
            .ok_or("the channel was not granted")?;
        Ok(BeaconProc::new(
            c.rate_hz,
            c.hz,
            bandwidth(s),
            threshold(s),
            min_ms(s) / 1000.0,
        ))
    }

    fn create_service(host: Host) -> Result<BeaconService, String> {
        Ok(BeaconService::new(host))
    }
}

/// A windowed-sinc low-pass (Blackman), `n` taps, cut-off `fc` of `rate`.
fn low_pass(fc: f64, rate: f64, n: usize) -> Vec<f32> {
    let m = (n - 1) as f64;
    let w = fc / rate;
    let mut h: Vec<f64> = (0..n)
        .map(|i| {
            let x = i as f64 - m / 2.0;
            let sinc = if x == 0.0 {
                2.0 * w
            } else {
                (std::f64::consts::TAU * w * x).sin() / (std::f64::consts::PI * x)
            };
            let a = std::f64::consts::TAU * i as f64 / m;
            sinc * (0.42 - 0.5 * a.cos() + 0.08 * (2.0 * a).cos())
        })
        .collect();
    let sum: f64 = h.iter().sum();
    h.iter_mut().for_each(|x| *x /= sum);
    h.into_iter().map(|x| x as f32).collect()
}

/// The DSP half.
pub struct BeaconProc {
    rate: f64,
    hz: f64,
    taps: Vec<f32>,
    hist: Vec<Complex32>,
    threshold: f64,
    min_s: f64,
    win: usize,
    acc: f64,
    acc_n: usize,
    floor_db: f64,
    level_db: f64,
    above: usize,
    below: usize,
    on: Option<On>,
    prev: Complex32,
    found: Vec<Frame>,
    next_status: f64,
    /// The plot's spectrum: the last `BINS` raw samples, power summed per
    /// bin over `SPEC_S`.
    spec_buf: Vec<Complex32>,
    spec_acc: Vec<f64>,
    spec_n: usize,
    spec_t: f64,
}

/// Bins of the `spec` plot's rows.
pub const BINS: usize = 64;
/// A `spec` row every this many seconds.
const SPEC_S: f64 = 0.1;

struct On {
    start: f64,
    power: f64,
    windows: usize,
    phase: Complex32,
}

impl BeaconProc {
    pub fn new(rate: f64, hz: f64, bandwidth: f64, threshold: f64, min_s: f64) -> Self {
        let taps = low_pass(bandwidth / 2.0, rate, 63);
        Self {
            rate,
            hz,
            hist: vec![Complex32::new(0.0, 0.0); taps.len() - 1],
            taps,
            threshold,
            min_s,
            win: ((rate * WINDOW_S) as usize).max(1),
            acc: 0.0,
            acc_n: 0,
            floor_db: f64::NAN,
            level_db: -150.0,
            above: 0,
            below: 0,
            on: None,
            prev: Complex32::new(0.0, 0.0),
            found: Vec::new(),
            next_status: 0.0,
            spec_buf: Vec::with_capacity(BINS),
            spec_acc: vec![0.0; BINS],
            spec_n: 0,
            spec_t: 0.0,
        }
    }

    /// A 64-point DFT of the samples gathered, added to the row; a row out
    /// every `SPEC_S` (bins from -rate/2 to +rate/2).
    fn spectrum(&mut self, x: Complex32, t: f64) {
        self.spec_buf.push(x);
        if self.spec_buf.len() < BINS {
            return;
        }
        for k in 0..BINS {
            let mut acc = Complex32::new(0.0, 0.0);
            for (n, v) in self.spec_buf.iter().enumerate() {
                let p = -std::f32::consts::TAU * (k * n) as f32 / BINS as f32;
                acc += v * Complex32::new(p.cos(), p.sin());
            }
            // fftshift: negative frequencies first
            self.spec_acc[(k + BINS / 2) % BINS] += f64::from(acc.norm_sqr());
        }
        self.spec_buf.clear();
        self.spec_n += 1;
        if t - self.spec_t >= SPEC_S {
            let n = self.spec_n.max(1) as f64 * (BINS * BINS) as f64;
            let row: Vec<f32> = self
                .spec_acc
                .iter()
                .map(|p| (10.0 * (p / n).max(1e-20).log10()) as f32)
                .collect();
            self.found.push(Frame::plot("spec", &row, t));
            self.spec_acc.iter_mut().for_each(|p| *p = 0.0);
            self.spec_n = 0;
            self.spec_t = t;
        }
    }

    /// One window's power at time `t` (its end).
    fn window(&mut self, db: f64, t: f64) {
        self.level_db = db;
        if self.floor_db.is_nan() {
            self.floor_db = db;
        }
        let over = db > self.floor_db + self.threshold;
        match &mut self.on {
            None => {
                // the floor follows the noise: down at once, up slowly
                self.floor_db = if db < self.floor_db {
                    db
                } else {
                    self.floor_db + 0.02
                };
                if over {
                    self.above += 1;
                    if self.above >= HOLD {
                        self.on = Some(On {
                            start: t - HOLD as f64 * WINDOW_S,
                            power: 0.0,
                            windows: 0,
                            phase: Complex32::new(0.0, 0.0),
                        });
                        self.below = 0;
                    }
                } else {
                    self.above = 0;
                }
            }
            Some(on) => {
                on.power += 10f64.powf(db / 10.0);
                on.windows += 1;
                if db < self.floor_db + self.threshold - 3.0 {
                    self.below += 1;
                    if self.below >= HOLD {
                        self.end(t - HOLD as f64 * WINDOW_S);
                    }
                } else {
                    self.below = 0;
                }
            }
        }
    }

    fn end(&mut self, end: f64) {
        let Some(on) = self.on.take() else {
            return;
        };
        self.above = 0;
        if end - on.start < self.min_s || on.windows == 0 {
            return;
        }
        let level = 10.0 * (on.power / on.windows as f64).log10();
        let offset = f64::from(on.phase.arg()) * self.rate / std::f64::consts::TAU;
        let b = json!({
            "start": on.start, "end": end, "hz": self.hz,
            "level_db": (level * 10.0).round() / 10.0,
            "snr": ((level - self.floor_db) * 10.0).round() / 10.0,
            "offset_hz": offset.round(),
        });
        self.found
            .push(Frame::data(b.to_string().into_bytes(), on.start));
    }
}

impl Proc for BeaconProc {
    fn process(&mut self, blocks: &[Block<'_>], _audio: &mut Vec<f32>) {
        let Some(b) = blocks.first() else {
            return;
        };
        if b.gap {
            // a hole: a burst in progress is dropped, the windows restart
            self.on = None;
            self.acc = 0.0;
            self.acc_n = 0;
            self.above = 0;
        }
        let mut buf = std::mem::take(&mut self.hist);
        let keep = buf.len();
        buf.extend_from_slice(b.iq);
        for i in 0..b.iq.len() {
            self.spectrum(b.iq[i], b.t0 + (i + 1) as f64 / self.rate);
            let w = &buf[i..i + self.taps.len()];
            let y: Complex32 = w.iter().zip(&self.taps).map(|(x, h)| x * h).sum();
            if let Some(on) = &mut self.on {
                on.phase += y * self.prev.conj();
            }
            self.prev = y;
            self.acc += f64::from(y.norm_sqr());
            self.acc_n += 1;
            if self.acc_n == self.win {
                let db = 10.0 * (self.acc / self.win as f64).max(1e-20).log10();
                let t = b.t0 + (i + 1) as f64 / self.rate;
                self.window(db, t);
                self.acc = 0.0;
                self.acc_n = 0;
            }
        }
        self.hist = buf[buf.len() - keep..].to_vec();
        let t = b.t0 + b.iq.len() as f64 / self.rate;
        if t >= self.next_status {
            self.next_status = t + 0.5;
            let snr = if self.floor_db.is_nan() {
                0.0
            } else {
                self.level_db - self.floor_db
            };
            let st = ChannelState {
                key: b.key.to_string(),
                label: "carrier".into(),
                hz: b.hz,
                state: if self.on.is_some() { "data" } else { "idle" }.into(),
                level_db: self.level_db as f32,
                snr_db: snr as f32,
            };
            self.found.push(Frame::channels(&[st], t));
        }
    }

    fn take(&mut self) -> Vec<Frame> {
        std::mem::take(&mut self.found)
    }

    fn meters(&self) -> Meters {
        let snr = if self.floor_db.is_nan() {
            0.0
        } else {
            self.level_db - self.floor_db
        };
        Meters {
            level_db: self.level_db as f32,
            agc_gain_db: None,
            decoder: Some(DecoderMeter {
                level: (snr / 30.0).clamp(0.0, 1.0) as f32,
                decoding: self.on.is_some(),
            }),
        }
    }

    fn finish(&mut self) {
        if let Some(on) = &self.on {
            let end = on.start + on.windows as f64 * WINDOW_S;
            self.end(end);
        }
    }
}

/// What the service knows of a frequency.
#[derive(Debug, Clone, Copy, Default)]
struct Heard {
    n: u64,
    last: f64,
    best_snr: f64,
}

/// Lines the log tab keeps.
const LOG_LINES: usize = 500;
/// The map picture: 5-minute slots of a day across, 0..60 dB SNR up.
const MAP_W: u32 = 288;
const MAP_H: usize = 60;

/// `HH:MM:SS` UTC of `t`.
fn hms(t: f64) -> String {
    let s = t.max(0.0) as u64 % 86_400;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// The service half: records, counts, the watch, a table of the
/// frequencies heard, a log, a map picture, plot markers.
pub struct BeaconService {
    host: Host,
    /// Watched frequencies (kHz), kept in the type's preferences file.
    watch: Vec<f64>,
    bursts: u64,
    last: Option<f64>,
    alert: Option<String>,
    /// Per frequency (kHz x 10).
    heard: BTreeMap<i64, Heard>,
    log: Vec<String>,
    /// Every burst of the run: (UTC, SNR).
    times: Vec<(f64, f64)>,
    /// The draggable mark on the channel plot (Hz from the VFO).
    mark_hz: f64,
    /// The active VFO's frequency, as the last frame told.
    vfo_hz: f64,
}

fn khz_of(v: &Value) -> Option<f64> {
    v.get("khz").and_then(Value::as_f64)
}

impl BeaconService {
    pub fn new(host: Host) -> Self {
        let watch = std::fs::read_to_string(host.dirs().config)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| {
                v.get("watch")?
                    .as_array()
                    .map(|a| a.iter().filter_map(Value::as_f64).collect())
            })
            .unwrap_or_default();
        Self {
            host,
            watch,
            bursts: 0,
            last: None,
            alert: None,
            heard: BTreeMap::new(),
            log: Vec::new(),
            times: Vec::new(),
            mark_hz: 500.0,
            vfo_hz: 0.0,
        }
    }

    fn watched(&self, khz: f64) -> bool {
        self.watch.iter().any(|w| (w - khz).abs() < 0.05)
    }

    fn save(&self) -> Result<(), String> {
        let path = self.host.dirs().config;
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, json!({ "watch": self.watch }).to_string())
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    fn toggle(&mut self, khz: f64) -> String {
        let text = if self.watched(khz) {
            self.watch.retain(|w| (w - khz).abs() >= 0.05);
            format!("not watching {khz:.1} kHz")
        } else {
            self.watch.push(khz);
            format!("watching {khz:.1} kHz")
        };
        match self.save() {
            Ok(()) => text,
            Err(e) => format!("{text} (not saved: {e})"),
        }
    }

    fn watch_text(&self) -> String {
        if self.watch.is_empty() {
            return "none".into();
        }
        self.watch
            .iter()
            .map(|k| format!("{k:.1}"))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn note(&mut self, line: String) {
        self.log.push(line);
        if self.log.len() > LOG_LINES {
            self.log.remove(0);
        }
    }

    /// The table's rows `first..first + count`, the busiest first.
    fn freq_rows(&self, first: usize, count: usize) -> Rows {
        let mut all: Vec<(&i64, &Heard)> = self.heard.iter().collect();
        all.sort_by(|a, b| b.1.n.cmp(&a.1.n).then(a.0.cmp(b.0)));
        let items = all
            .iter()
            .skip(first)
            .take(count.max(1))
            .map(|(k, h)| {
                let khz = **k as f64 / 10.0;
                Row::new(
                    format!("{khz:.1}"),
                    vec![
                        format!("{khz:.1}"),
                        h.n.to_string(),
                        format!("{:.0}", h.best_snr),
                        hms(h.last),
                        if self.watched(khz) { "yes" } else { "" }.into(),
                    ],
                )
            })
            .collect();
        Rows {
            total: all.len(),
            first,
            items,
        }
    }

    /// The map of the run's bursts: brighter where more.
    fn make_map(&self) -> Result<(), String> {
        let mut grid = vec![0u32; MAP_W as usize * MAP_H];
        for (t, snr) in &self.times {
            let x = (t.max(0.0) as u64 % 86_400 / 300) as usize;
            let y = MAP_H - 1 - (snr.clamp(0.0, MAP_H as f64 - 1.0) as usize);
            grid[y * MAP_W as usize + x] += 1;
        }
        let top = grid.iter().copied().max().unwrap_or(0).max(1);
        let px: Vec<u8> = grid
            .iter()
            .map(|&n| {
                if n == 0 {
                    16
                } else {
                    (80 + 175 * n / top) as u8
                }
            })
            .collect();
        self.host.picture_begin(
            "map",
            MAP_W,
            PictureFormat::Gray8,
            "Bursts by time of day and SNR",
        )?;
        for row in px.chunks(MAP_W as usize) {
            self.host.picture_rows("map", row)?;
        }
        self.host.picture_end("map")
    }

    /// The kHz a command is about: the table's row, else the record.
    fn khz_in(c: &Command) -> Option<f64> {
        c.row
            .as_deref()
            .and_then(|r| r.parse().ok())
            .or_else(|| c.record.as_ref().and_then(khz_of))
    }
}

impl Service for BeaconService {
    fn input(&mut self, vfo: &VfoInfo, frame: &Frame) {
        if frame.kind != FrameKind::Data {
            return;
        }
        let Ok(b) = serde_json::from_slice::<Value>(&frame.data) else {
            return;
        };
        self.vfo_hz = vfo.hz;
        let f = |k: &str| b.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        let khz = ((f("hz") + f("offset_hz")) / 100.0).round() / 10.0;
        let dur = ((f("end") - f("start")) * 100.0).round() / 100.0;
        let watched = self.watched(khz);
        let rec = json!({
            "utc": f("start"), "khz": khz, "vfo": vfo.name, "dur_s": dur,
            "snr": f("snr"), "level_db": f("level_db"), "offset_hz": f("offset_hz"),
            "watched": watched,
        });
        if let Err(e) = self.host.emit_record(&rec) {
            self.host.log(LogLevel::Warning, &e);
        }
        self.host.count("bursts", 1);
        self.bursts += 1;
        self.last = Some(f("start"));
        let h = self.heard.entry((khz * 10.0).round() as i64).or_default();
        h.n += 1;
        h.last = f("start");
        h.best_snr = h.best_snr.max(f("snr"));
        self.times.push((f("start"), f("snr")));
        self.note(format!(
            "{} UTC  {khz:.1} kHz  {dur:.2} s  SNR {:.0} dB  ({})",
            hms(f("start")),
            f("snr"),
            vfo.name
        ));
        if watched {
            let text = format!(
                "WATCH {khz:.1} kHz: a burst of {dur:.2} s, SNR {:.0} dB ({})",
                f("snr"),
                vfo.name
            );
            self.host
                .notify("Beacon: a watched frequency", &text, false);
            self.host.bell();
            self.host.report(LogLevel::Info, &text);
            self.alert = Some(text);
        }
    }

    fn view(&mut self, vp: &Viewport) -> View {
        let item = MenuItem::new;
        let (first, count) = if vp.tab == "freqs" {
            (vp.first, vp.count)
        } else {
            (0, 20)
        };
        let col = Column::new;
        // the mark, and the watched frequencies inside the channel plot
        let mut chan = vec![Marker {
            id: "mark".into(),
            x: self.mark_hz,
            width: 0.0,
            label: format!("mark {:+.0}", self.mark_hz),
            drag: true,
        }];
        chan.extend(self.watch.iter().map(|k| Marker {
            id: format!("w{k}"),
            x: k * 1000.0 - self.vfo_hz,
            width: 100.0,
            label: format!("{k:.1}"),
            drag: false,
        }));
        View {
            status: format!(
                "bursts: {} this run  watching: {}",
                self.bursts,
                self.watch_text()
            ),
            banner: self.alert.as_ref().map(|t| Banner {
                text: format!("{t}  [a: acknowledge]"),
                level: Level::Alert,
            }),
            tabs: vec![
                Tab::records("bursts", "Bursts"),
                Tab {
                    id: "freqs".into(),
                    title: "Frequencies".into(),
                    kind: TabKind::Table {
                        columns: vec![
                            col("khz", "kHz", 9).right(),
                            col("n", "Bursts", 7).right(),
                            col("snr", "Best SNR", 9).right(),
                            col("last", "Last UTC", 9),
                            col("w", "Watched", 7),
                        ],
                        rows: self.freq_rows(first, count),
                    },
                },
                Tab {
                    id: "chans".into(),
                    title: "Channels".into(),
                    kind: TabKind::Channels,
                },
                Tab {
                    id: "chan".into(),
                    title: "Channel".into(),
                    kind: TabKind::Plot {
                        plot: "chan".into(),
                    },
                },
                Tab {
                    id: "spec".into(),
                    title: "Rows".into(),
                    kind: TabKind::Plot {
                        plot: "spec".into(),
                    },
                },
                Tab {
                    id: "log".into(),
                    title: "Log".into(),
                    kind: TabKind::Text {
                        lines: self.log.clone(),
                    },
                },
                Tab {
                    id: "map".into(),
                    title: "Map".into(),
                    kind: TabKind::Picture {
                        picture: "map".into(),
                    },
                },
            ],
            tab: "bursts".into(),
            detail: None,
            fkeys: vec![
                (1, "Help".into(), "help".into()),
                (3, "View".into(), "next_tab".into()),
                (4, "Watch".into(), "watch".into()),
                (5, "Copy".into(), "copy".into()),
                (6, "Detail".into(), "detail".into()),
                (7, "Search".into(), "search".into()),
                (8, "Follow".into(), "follow".into()),
                (9, "Menu".into(), "menu".into()),
            ],
            menus: vec![
                Menu {
                    title: "View".into(),
                    items: vec![
                        item("Bursts", "", "tab:bursts"),
                        item("Frequencies", "", "tab:freqs"),
                        item("Channels", "", "tab:chans"),
                        item("Channel plot", "", "tab:chan"),
                        item("The plugin's rows", "", "tab:spec"),
                        item("Log", "", "tab:log"),
                        item("Map", "", "tab:map"),
                        item("Detail", "F6", "detail"),
                        item("Follow the newest", "F8", "follow"),
                        item("Search...", "F7", "search"),
                        item("Another day...", "d", "day"),
                        item("Today", "", "today"),
                    ],
                },
                Menu {
                    title: "Watch".into(),
                    items: vec![
                        item("Watch the burst's frequency", "w", "watch"),
                        item("Watch a frequency...", "", "watch_add"),
                        item("Clear the watch list", "", "clear_watch"),
                        item("Acknowledge the alert", "a", "ack"),
                    ],
                },
                Menu {
                    title: "Tune".into(),
                    items: vec![
                        item("Tune to the burst", "t", "tune"),
                        item("Make the map picture", "m", "map"),
                    ],
                },
            ],
            letters: vec![
                ("w".into(), "watch".into()),
                ("a".into(), "ack".into()),
                ("t".into(), "tune".into()),
                ("m".into(), "map".into()),
            ],
            markers: BTreeMap::from([("chan".to_string(), chan)]),
        }
    }

    fn command(&mut self, c: &Command) -> Vec<Effect> {
        let notice = |text: String| vec![Effect::Notice { text }];
        let khz = Self::khz_in(c);
        match c.cmd.as_str() {
            "watch" => match khz {
                Some(k) => notice(self.toggle(k)),
                None => notice("no burst selected".into()),
            },
            "watch_add" => vec![Effect::Prompt {
                title: "Watch a frequency (kHz)".into(),
                cmd: "watch_add_text".into(),
                value: String::new(),
            }],
            "watch_add_text" => match c.text.as_deref().map(str::trim).map(str::parse::<f64>) {
                Some(Ok(k)) if k > 0.0 => notice(self.toggle((k * 10.0).round() / 10.0)),
                _ => notice("not a frequency in kHz".into()),
            },
            "clear_watch" => {
                self.watch.clear();
                match self.save() {
                    Ok(()) => notice("the watch list is empty".into()),
                    Err(e) => notice(e),
                }
            }
            "ack" => {
                self.alert = None;
                vec![Effect::Redraw]
            }
            // Enter or a second click on a frequency tunes to it
            "tune" | "activate" | "enter" if c.cmd == "tune" || c.tab == "freqs" => match khz {
                Some(k) => vec![Effect::Tune {
                    hz: k * 1000.0,
                    settings: None,
                }],
                None => notice("no burst selected".into()),
            },
            "select" => Vec::new(),
            "map" => match self.make_map() {
                Ok(()) => notice("the map is made (tab Map)".into()),
                Err(e) => notice(e),
            },
            "plot_click" => notice(format!(
                "{:+.0} Hz from the VFO ({})",
                c.x.unwrap_or(0.0),
                c.plot.as_deref().unwrap_or("?")
            )),
            "marker_moved" if c.marker.as_deref() == Some("mark") => {
                self.mark_hz = c.x.unwrap_or(self.mark_hz).round();
                notice(format!("the mark is at {:+.0} Hz", self.mark_hz))
            }
            _ => Vec::new(),
        }
    }
}

export_plugin!(Beacon);

#[cfg(test)]
mod tests {
    use super::*;

    /// `on` seconds of a carrier at `offset` Hz between silences, in noise.
    fn signal(offset: f64, quiet: f64, on: f64) -> Vec<Complex32> {
        let mut seed = 12345u32;
        let mut noise = move || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5
        };
        let n = |s: f64| (s * RATE) as usize;
        (0..n(quiet) + n(on) + n(quiet))
            .map(|i| {
                let carrier = if i >= n(quiet) && i < n(quiet) + n(on) {
                    let p = std::f64::consts::TAU * offset * i as f64 / RATE;
                    Complex32::new(p.cos() as f32, p.sin() as f32) * 0.3
                } else {
                    Complex32::new(0.0, 0.0)
                };
                carrier + Complex32::new(noise(), noise()) * 0.01
            })
            .collect()
    }

    fn run(p: &mut BeaconProc, x: &[Complex32]) {
        for (k, chunk) in x.chunks(400).enumerate() {
            let b = Block {
                key: "b",
                hz: 7_030_000.0,
                rate_hz: RATE,
                iq: chunk,
                t0: 1000.0 + (k * 400) as f64 / RATE,
                gap: false,
            };
            p.process(&[b], &mut Vec::new());
        }
        p.finish();
    }

    #[test]
    fn a_burst_is_found_with_its_time_length_and_offset() {
        let mut p = BeaconProc::new(RATE, 7_030_000.0, 2400.0, 10.0, 0.05);
        run(&mut p, &signal(300.0, 1.0, 0.8));
        let data: Vec<Value> = p
            .take()
            .into_iter()
            .filter(|f| f.kind == FrameKind::Data)
            .map(|f| serde_json::from_slice(&f.data).unwrap())
            .collect();
        assert_eq!(data.len(), 1, "{data:?}");
        let b = &data[0];
        let g = |k: &str| b[k].as_f64().unwrap();
        assert!((g("start") - 1001.0).abs() < 0.05, "{b}");
        assert!((g("end") - g("start") - 0.8).abs() < 0.05, "{b}");
        assert!((g("offset_hz") - 300.0).abs() < 5.0, "{b}");
        assert!(g("snr") > 20.0, "{b}");
    }

    #[test]
    fn a_blip_shorter_than_the_shortest_is_not_a_burst() {
        let mut p = BeaconProc::new(RATE, 7_030_000.0, 2400.0, 10.0, 0.2);
        run(&mut p, &signal(0.0, 0.5, 0.1));
        assert!(p.take().iter().all(|f| f.kind != FrameKind::Data));
    }
}
