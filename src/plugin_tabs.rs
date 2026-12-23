//! A plugin view's tabs beyond the records (0.6.3-b, spec 47.8-47.9): the
//! plugin's virtualized tables, text, every VFO's channels from the procs'
//! status frames, the pictures the service makes (kept, drawn, saved as
//! PNG), and the declared plots (the channel's spectrum, the audio's, or
//! the proc's own rows) with the plugin's markers.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;
use shellsdr_plugin::{ChannelState, Column, Command, PlotDecl, PlotSource, Rows, TabKind};

use crate::app::AppState;
use crate::ui::spectrum::DbRange;
use crate::ui::waterfall::WaterfallHistory;
use crate::vfo::types::plugin::service::PicEvent;

/// The most bytes one picture keeps (rows past it are dropped).
pub const MAX_PICTURE_BYTES: usize = 64 << 20;
/// Rows a plugin plot's waterfall keeps.
const PLOT_ROWS: usize = 256;

/// A picture the service makes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Picture {
    pub title: String,
    pub width: u32,
    /// Bytes per pixel: 1 gray, 3 RGB.
    pub bpp: u8,
    pub data: Vec<u8>,
    /// `picture_end` came.
    pub done: bool,
    /// Rows dropped past `MAX_PICTURE_BYTES`.
    pub dropped: bool,
    pub saved: Option<PathBuf>,
}

impl Picture {
    fn row_bytes(&self) -> usize {
        self.width as usize * usize::from(self.bpp)
    }

    pub fn height(&self) -> usize {
        self.data.len() / self.row_bytes().max(1)
    }

    /// The newest rows that fill an area `aspect` (width / height) wide,
    /// every `step`th pixel so that at most `max` pixels remain: (width,
    /// height, pixels of `bpp` bytes) for a window's pixel overlay.
    pub fn tail_pixels(&self, aspect: f64, max: usize) -> (usize, usize, Vec<u8>) {
        let w = self.width as usize;
        let h = self.height();
        let rows = if aspect > 0.0 {
            ((w as f64 / aspect).ceil() as usize).clamp(1, h.max(1))
        } else {
            h
        }
        .min(h);
        let first = h - rows;
        let mut step = 1;
        while w.div_ceil(step) * rows.div_ceil(step) > max.max(1) {
            step += 1;
        }
        let bpp = usize::from(self.bpp);
        let (ow, oh) = (w.div_ceil(step), rows.div_ceil(step));
        let mut out = Vec::with_capacity(ow * oh * bpp);
        for y in (first..h).step_by(step) {
            let row = &self.data[y * w * bpp..(y + 1) * w * bpp];
            if step == 1 {
                out.extend_from_slice(row);
            } else {
                for x in (0..w).step_by(step) {
                    out.extend_from_slice(&row[x * bpp..(x + 1) * bpp]);
                }
            }
        }
        (ow, oh, out)
    }

    /// The pixel at (x, y) as RGB.
    pub fn rgb(&self, x: usize, y: usize) -> (u8, u8, u8) {
        let i = (y * self.width as usize + x) * usize::from(self.bpp);
        match (self.bpp, self.data.get(i..i + usize::from(self.bpp))) {
            (1, Some([g])) => (*g, *g, *g),
            (3, Some([r, g, b])) => (*r, *g, *b),
            _ => (0, 0, 0),
        }
    }

    /// Write it as a PNG.
    pub fn save_png(&self, path: &Path) -> Result<(), String> {
        let h = self.height();
        if h == 0 {
            return Err("the picture has no rows".into());
        }
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let f = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut enc = png::Encoder::new(std::io::BufWriter::new(f), self.width, h as u32);
        enc.set_color(if self.bpp == 1 {
            png::ColorType::Grayscale
        } else {
            png::ColorType::Rgb
        });
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc
            .write_header()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        w.write_image_data(&self.data[..h * self.row_bytes()])
            .map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// Apply the service's picture steps; the ids finished by them.
pub fn apply_pictures(pics: &mut BTreeMap<String, Picture>, events: Vec<PicEvent>) -> Vec<String> {
    let mut done = Vec::new();
    for e in events {
        match e {
            PicEvent::Begin {
                id,
                width,
                bpp,
                title,
            } => {
                pics.insert(
                    id,
                    Picture {
                        title,
                        width,
                        bpp,
                        ..Picture::default()
                    },
                );
            }
            PicEvent::Rows { id, bytes } => {
                if let Some(p) = pics.get_mut(&id).filter(|p| !p.done) {
                    let rb = p.row_bytes().max(1);
                    let whole = bytes.len() / rb * rb;
                    if p.data.len() + whole > MAX_PICTURE_BYTES {
                        p.dropped = true;
                    } else {
                        p.data.extend_from_slice(&bytes[..whole]);
                    }
                }
            }
            PicEvent::End { id } => {
                if let Some(p) = pics.get_mut(&id).filter(|p| !p.done) {
                    p.done = true;
                    done.push(id);
                }
            }
        }
    }
    done
}

/// `YYYY-MM-DD_HH-MM-SS_<id>.png` of local time `utc + offset`.
pub fn picture_file_name(utc: i64, offset: i32, id: &str) -> String {
    let safe: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!(
        "{}_{}_{safe}.png",
        crate::dsc::time::local_date(utc, offset),
        crate::dsc::time::local_time(utc, offset).replace(':', "-")
    )
}

/// A plugin plot's rows (dB).
#[derive(Debug)]
pub struct PlotRows {
    pub history: WaterfallHistory,
    pub range: DbRange,
    pub last: Vec<f32>,
}

impl Default for PlotRows {
    fn default() -> Self {
        Self {
            history: WaterfallHistory::new(PLOT_ROWS),
            range: DbRange::default(),
            last: Vec::new(),
        }
    }
}

impl PlotRows {
    pub fn push(&mut self, row: Vec<f32>) {
        if row.is_empty() {
            return;
        }
        if self.last.len() != row.len() {
            self.history.clear();
        }
        self.range.observe(&row);
        self.history.push(row.clone());
        self.last = row;
    }
}

/// A plot frame's dB values (native-endian `f32`, as the SDK writes them).
pub fn plot_row(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
        .filter(|v| v.is_finite())
        .collect()
}

/// A status frame's channels (`{"channels": [...]}`).
pub fn parse_channels(bytes: &[u8]) -> Vec<ChannelState> {
    serde_json::from_slice::<Value>(bytes)
        .ok()
        .and_then(|v| serde_json::from_value(v.get("channels")?.clone()).ok())
        .unwrap_or_default()
}

/// What the tab in view is.
#[derive(Debug, Clone, PartialEq)]
pub enum Shown {
    Records,
    Table(Vec<Column>, Rows),
    Text(Vec<String>),
    Channels,
    Picture(String),
    Plot(PlotDecl),
    None,
}

impl AppState {
    /// The tab in view, with what it carries.
    pub fn plugin_shown(&self) -> Shown {
        let Some(view) = self.plugin_view() else {
            return Shown::None;
        };
        let tab = self.plugin_tab();
        let Some(t) = view.tabs.iter().find(|t| Some(&t.id) == tab.as_ref()) else {
            return Shown::None;
        };
        match &t.kind {
            TabKind::Records => Shown::Records,
            TabKind::Table { columns, rows } => Shown::Table(columns.clone(), rows.clone()),
            TabKind::Text { lines } => Shown::Text(lines.clone()),
            TabKind::Channels => Shown::Channels,
            TabKind::Picture { picture } => Shown::Picture(picture.clone()),
            TabKind::Plot { plot } => self
                .plugin_active()
                .and_then(|ty| ty.describe.plots.iter().find(|p| p.id == *plot))
                .map_or(Shown::None, |d| Shown::Plot(d.clone())),
        }
    }

    /// Every VFO's channels of the active plugin type: (VFO, its Hz, the
    /// channel).
    pub fn plugin_channels(&self) -> Vec<(String, f64, ChannelState)> {
        let Some(ty) = self.plugin_active() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for ((t, vfo), bytes) in &self.plugins.status {
            if t != ty.type_id() {
                continue;
            }
            let hz = self
                .radio
                .vfos()
                .iter()
                .find(|v| v.name == *vfo)
                .map_or(0.0, |v| v.frequency_hz as f64);
            out.extend(
                parse_channels(bytes)
                    .into_iter()
                    .map(|c| (vfo.clone(), hz, c)),
            );
        }
        out
    }

    /// The plugin plot `id`'s rows for the active VFO.
    pub fn plugin_plot_rows(&self, id: &str) -> Option<&PlotRows> {
        let ty = self.plugin_active()?;
        let vfo = &self.radio.active().name;
        self.plugins
            .plots
            .get(&(ty.type_id().to_string(), vfo.clone(), id.to_string()))
    }

    /// The key of the table row under the cursor.
    pub fn plugin_row_key(&self) -> Option<String> {
        let p = self.plugin_svc()?;
        let Shown::Table(_, rows) = self.plugin_shown() else {
            return None;
        };
        rows.items
            .get(p.ui.row_sel.checked_sub(rows.first)?)
            .map(|r| r.key.clone())
    }

    /// A click on the plot in view at `x` (its axis's unit); `tol` is the
    /// width of a column there. A marker picked earlier is placed there
    /// (`marker_moved`); else a draggable marker within a column is picked;
    /// else the plugin gets `plot_click`.
    pub fn plugin_plot_click(&mut self, x: f64, tol: f64) {
        let Shown::Plot(decl) = self.plugin_shown() else {
            return;
        };
        let Some(ty) = self.plugin_active() else {
            return;
        };
        let markers = self
            .plugin_view()
            .and_then(|v| v.markers.get(&decl.id).cloned())
            .unwrap_or_default();
        let picked = self.plugin_svc_mut().and_then(|p| p.ui.marker_pick.take());
        let (cmd, marker) = if let Some(m) = picked {
            ("marker_moved", Some(m))
        } else if let Some(m) = markers
            .iter()
            .filter(|m| m.drag && (m.x - x).abs() <= tol.max(m.width / 2.0))
            .min_by(|a, b| (a.x - x).abs().total_cmp(&(b.x - x).abs()))
        {
            let label = if m.label.is_empty() { &m.id } else { &m.label };
            let text = format!("{label}: click where it goes");
            if let Some(p) = self.plugin_svc_mut() {
                p.ui.marker_pick = Some(m.id.clone());
            }
            self.plugin_notice(text);
            return;
        } else {
            ("plot_click", None)
        };
        let c = Command {
            cmd: cmd.into(),
            tab: self.plugin_tab().unwrap_or_default(),
            x: Some(x),
            plot: Some(decl.id.clone()),
            marker,
            ..Default::default()
        };
        self.plugin_send(ty, c);
    }

    /// The x axis of a plot: (left, span) in its unit.
    pub fn plugin_plot_axis(&self, decl: &PlotDecl) -> (f64, f64) {
        match decl.source {
            PlotSource::Channel => {
                let span = self.zoom_span_hz;
                let c = self.view.as_ref().map_or(0.0, |v| v.center_offset);
                (c - span / 2.0, span)
            }
            PlotSource::Audio => (0.0, crate::ui::vfo_view::AUDIO_VIEW_HZ),
            PlotSource::Plugin => (0.0, decl.span.max(0.0)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_gets_the_newest_rows_that_fill_it_and_no_more_pixels() {
        let p = Picture {
            title: "T".into(),
            width: 4,
            bpp: 1,
            data: (0..40).collect(),
            done: true,
            ..Picture::default()
        };
        // twice as wide as high: the last 2 rows
        assert_eq!(p.tail_pixels(2.0, 1000), (4, 2, (32..40).collect()));
        // taller than the picture: all 10 rows
        assert_eq!(p.tail_pixels(0.1, 1000).1, 10);
        // at most 10 pixels: every 2nd pixel of every 2nd row
        let (w, h, px) = p.tail_pixels(0.1, 10);
        assert_eq!((w, h), (2, 5));
        assert_eq!(px[..4], [0, 2, 8, 10]);
    }

    #[test]
    fn a_picture_grows_by_whole_rows_and_ends_once() {
        let mut pics = BTreeMap::new();
        let ev = vec![
            PicEvent::Begin {
                id: "p".into(),
                width: 2,
                bpp: 3,
                title: "T".into(),
            },
            PicEvent::Rows {
                id: "p".into(),
                bytes: vec![255, 0, 0, 0, 255, 0, 9],
            },
            PicEvent::Rows {
                id: "q".into(),
                bytes: vec![1; 6],
            },
            PicEvent::End { id: "p".into() },
            PicEvent::End { id: "p".into() },
        ];
        assert_eq!(apply_pictures(&mut pics, ev), ["p"]);
        let p = &pics["p"];
        assert_eq!((p.height(), p.rgb(1, 0)), (1, (0, 255, 0)));
        assert!(p.done && !pics.contains_key("q"));
        // rows after the end are not taken
        apply_pictures(
            &mut pics,
            vec![PicEvent::Rows {
                id: "p".into(),
                bytes: vec![0; 6],
            }],
        );
        assert_eq!(pics["p"].height(), 1);
    }

    #[test]
    fn a_picture_is_saved_as_png() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/plugin-tabs-tests");
        let _ = std::fs::remove_dir_all(&dir);
        let p = Picture {
            width: 3,
            bpp: 1,
            data: vec![0, 128, 255, 255, 128, 0],
            ..Picture::default()
        };
        let path = dir.join("x.png");
        p.save_png(&path).unwrap();
        let dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap()));
        let r = dec.read_info().unwrap();
        assert_eq!((r.info().width, r.info().height), (3, 2));
        assert!(Picture::default().save_png(&path).is_err());
    }

    #[test]
    fn names_rows_and_channels() {
        assert_eq!(
            picture_file_name(1_796_904_000, 3600, "burst map"),
            "2026-12-10_13-00-00_burst_map.png"
        );
        let b: Vec<u8> = [-50.0f32, f32::NAN, -20.0]
            .iter()
            .flat_map(|x| x.to_ne_bytes())
            .collect();
        assert_eq!(plot_row(&b), [-50.0, -20.0]);
        let ch = parse_channels(br#"{"channels":[{"key":"b","state":"data","snr_db":12.5}]}"#);
        assert_eq!((ch[0].key.as_str(), ch[0].snr_db), ("b", 12.5));
        assert!(parse_channels(b"nonsense").is_empty());
        let mut r = PlotRows::default();
        r.push(vec![-10.0, -20.0]);
        r.push(vec![-10.0; 3]);
        assert_eq!(r.history.len(), 1, "a new width starts over");
    }
}
