//! The FM band scan (0.6.8-b, SPECIFICATION 65.7), its pure part: the
//! bands, their channel grids, the pieces of the band a span covers, the
//! stations a spectrum frame shows, and the result table.

use serde::{Deserialize, Serialize};

use super::decoder::pty_name;
use super::log::stamp;

/// The band to scan.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScanBand {
    /// 87.5–108 MHz, 100 kHz (CCIR).
    #[default]
    Europe,
    /// 87.9–107.9 MHz, 200 kHz.
    Americas,
    /// 76–95 MHz, 100 kHz.
    Japan,
    /// 65.8–74 MHz, 10 kHz (OIRT, 30 kHz channels).
    Oirt,
    /// 64–108 MHz: 10 kHz below 76 MHz, 100 kHz above.
    Wide,
    /// From the `Scan from` / `Scan to` / `Scan step` settings.
    Custom,
}

impl ScanBand {
    pub const ALL: [ScanBand; 6] = [
        ScanBand::Europe,
        ScanBand::Americas,
        ScanBand::Japan,
        ScanBand::Oirt,
        ScanBand::Wide,
        ScanBand::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ScanBand::Europe => "Europe 87.5–108",
            ScanBand::Americas => "Americas 87.9–107.9",
            ScanBand::Japan => "Japan 76–95",
            ScanBand::Oirt => "OIRT 65.8–74",
            ScanBand::Wide => "Wide 64–108",
            ScanBand::Custom => "Custom",
        }
    }
}

/// A band's channels: from, to (Hz) and the grid step (kHz) of each part.
#[derive(Debug, Clone, PartialEq)]
pub struct BandPlan {
    pub parts: Vec<(u64, u64, u64)>,
}

impl BandPlan {
    /// The plan of `band`; `custom` = (from MHz, to MHz, step kHz).
    pub fn of(band: ScanBand, custom: (f64, f64, f64)) -> Self {
        let mhz = |m: f64| (m * 1e6).round() as u64;
        let parts = match band {
            ScanBand::Europe => vec![(mhz(87.5), mhz(108.0), 100_000)],
            ScanBand::Americas => vec![(mhz(87.9), mhz(107.9), 200_000)],
            ScanBand::Japan => vec![(mhz(76.0), mhz(95.0), 100_000)],
            ScanBand::Oirt => vec![(mhz(65.8), mhz(74.0), 10_000)],
            ScanBand::Wide => vec![
                (mhz(64.0), mhz(75.99), 10_000),
                (mhz(76.0), mhz(108.0), 100_000),
            ],
            ScanBand::Custom => {
                let (a, b, s) = custom;
                let (lo, hi) = (a.min(b), a.max(b));
                vec![(
                    mhz(lo),
                    mhz(hi),
                    ((s.clamp(10.0, 1000.0) / 10.0).round() * 10_000.0) as u64,
                )]
            }
        };
        Self { parts }
    }

    /// Every channel, ascending.
    pub fn grid(&self) -> Vec<u64> {
        let mut g = Vec::new();
        for (from, to, step) in &self.parts {
            let mut f = *from;
            while f <= *to {
                g.push(f);
                f += (*step).max(1);
            }
        }
        g
    }

    pub fn lo(&self) -> u64 {
        self.parts.first().map_or(0, |p| p.0)
    }

    pub fn hi(&self) -> u64 {
        self.parts.last().map_or(0, |p| p.1)
    }

    /// `87.5–108.0 MHz`.
    pub fn label(&self) -> String {
        format!(
            "{:.1}–{:.1} MHz",
            self.lo() as f64 / 1e6,
            self.hi() as f64 / 1e6
        )
    }
}

/// A channel within this of the center is the DC spike's (Hz).
pub const DC_GUARD_HZ: f64 = 40_000.0;
/// The channel power is averaged over ± this (Hz).
const WINDOW_HZ: f64 = 50_000.0;
/// A station is the strongest within ± this (Hz): about a channel.
const PEAK_HZ: f64 = 150_000.0;

/// Whether `f` is looked at in a piece centered at `center` of span
/// `span` (Hz).
pub fn covers(center: u64, span: f64, f: u64) -> bool {
    covers_with(center, span, f, DC_GUARD_HZ)
}

/// The same with the DC guard `guard` (0 for a fixed center: a recording
/// centered on its station).
pub fn covers_with(center: u64, span: f64, f: u64, guard: f64) -> bool {
    let off = (f as f64 - center as f64).abs();
    off <= (0.4 * span - WINDOW_HZ).max(0.0) && off >= guard
}

/// The centers of the pieces that cover every channel of `grid` with a
/// span of `span` Hz.
pub fn pieces(grid: &[u64], span: f64) -> Vec<u64> {
    let mut out: Vec<u64> = Vec::new();
    let reach = (0.4 * span - WINDOW_HZ).max(DC_GUARD_HZ + 10_000.0);
    for &f in grid {
        if out.iter().any(|c| covers(*c, span, f)) {
            continue;
        }
        // a new piece with this channel near its low edge
        let c = f as f64 + reach - 1.0;
        let c = if covers(c as u64, span, f) {
            c as u64
        } else {
            f + DC_GUARD_HZ as u64 + 10_000
        };
        out.push(c);
    }
    out
}

/// The channel power (dB) at `f` in a DC-centered frame of `span` around
/// `center`: the mean power over ±50 kHz.
pub fn level_at(frame: &[f32], center: u64, span: f64, f: u64) -> Option<f32> {
    let n = frame.len();
    if n == 0 || span <= 0.0 {
        return None;
    }
    let bin = |hz: f64| ((hz - center as f64) / span + 0.5) * n as f64;
    let a = bin(f as f64 - WINDOW_HZ).floor();
    let b = bin(f as f64 + WINDOW_HZ).ceil();
    if a < 0.0 || b > n as f64 {
        return None;
    }
    let (a, b) = (a as usize, (b as usize).max(a as usize + 1).min(n));
    let p: f64 = frame[a..b]
        .iter()
        .map(|d| 10f64.powf(f64::from(*d) / 10.0))
        .sum::<f64>()
        / (b - a) as f64;
    Some((10.0 * p.max(1e-20).log10()) as f32)
}

/// The median of a frame (the noise floor, dB).
pub fn noise_floor(frame: &[f32]) -> f32 {
    let mut v: Vec<f32> = frame.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f32::total_cmp);
    v[v.len() / 2]
}

/// The stations of `grid` a frame shows: (frequency, dB over the noise),
/// at least `threshold` dB over it and the strongest within ±150 kHz.
/// `fixed`: the center cannot move (no DC guard).
pub fn stations(
    frame: &[f32],
    center: u64,
    span: f64,
    grid: &[u64],
    threshold: f32,
    fixed: bool,
) -> Vec<(u64, f32)> {
    let noise = noise_floor(frame);
    let guard = if fixed { 0.0 } else { DC_GUARD_HZ };
    let levels: Vec<(u64, f32)> = grid
        .iter()
        .filter(|f| covers_with(center, span, **f, guard))
        .filter_map(|f| Some((*f, level_at(frame, center, span, *f)? - noise)))
        .collect();
    levels
        .iter()
        .filter(|(f, l)| {
            *l >= threshold
                && levels.iter().all(|(g, m)| {
                    g == f || (*g as f64 - *f as f64).abs() > PEAK_HZ || m < l || (m == l && g > f)
                })
        })
        .copied()
        .collect()
}

/// A station the scan found.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Found {
    pub freq_hz: u64,
    /// dB over the noise.
    pub level_db: f32,
    pub pi: Option<u16>,
    pub name: String,
    pub pty: u8,
    pub quality: f32,
    pub stereo: bool,
    pub rt: String,
    /// When (UTC s) and the local offset then (minutes).
    pub t: f64,
    pub off: i32,
}

/// The table as Markdown.
pub fn markdown(band: &str, started: (f64, i32), found: &[Found]) -> Vec<String> {
    let mut out = vec![
        format!("# FM band scan {band}"),
        String::new(),
        format!(
            "{} · {} stations, {} with RDS",
            stamp(started.0, started.1),
            found.len(),
            found.iter().filter(|f| f.pi.is_some()).count()
        ),
        String::new(),
        "| MHz | Station | PI | Type | RDS | Level | Stereo | RadioText |".into(),
        "|---|---|---|---|---|---|---|---|".into(),
    ];
    for f in found {
        let (pi, ty, q) = match f.pi {
            Some(pi) => (
                format!("{pi:04X}"),
                pty_name(f.pty).to_string(),
                format!("{:.0}%", 100.0 * f.quality),
            ),
            None => ("".into(), "".into(), "none".into()),
        };
        out.push(format!(
            "| {} | {} | {pi} | {ty} | {q} | {:+.0} dB | {} | {} |",
            mhz_short(f.freq_hz),
            f.name.replace('|', "\\|"),
            f.level_db,
            if f.stereo { "yes" } else { "" },
            f.rt.replace('|', "\\|")
        ));
    }
    out
}

/// `88.3` / `66.44`: MHz with as many decimals as needed.
pub fn mhz_short(hz: u64) -> String {
    let s = format!("{:.2}", hz as f64 / 1e6);
    if s.ends_with('0') {
        s[..s.len() - 1].to_string()
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bands_have_their_grids() {
        let eu = BandPlan::of(ScanBand::Europe, (0.0, 0.0, 0.0)).grid();
        assert_eq!(
            (eu[0], eu[1], *eu.last().unwrap(), eu.len()),
            (87_500_000, 87_600_000, 108_000_000, 206)
        );
        let oirt = BandPlan::of(ScanBand::Oirt, (0.0, 0.0, 0.0)).grid();
        assert_eq!(
            (oirt[0], oirt[1], oirt.len()),
            (65_800_000, 65_810_000, 821)
        );
        let wide = BandPlan::of(ScanBand::Wide, (0.0, 0.0, 0.0));
        assert_eq!(wide.label(), "64.0–108.0 MHz");
        let g = wide.grid();
        assert!(g.contains(&64_000_000) && g.contains(&75_990_000) && g.contains(&76_100_000));
        assert!(!g.contains(&76_110_000));
        let c = BandPlan::of(ScanBand::Custom, (74.0, 64.0, 30.0)).grid();
        assert_eq!(
            (c[0], c[1], *c.last().unwrap()),
            (64_000_000, 64_030_000, 73_990_000)
        );
        assert_eq!(mhz_short(88_300_000), "88.3");
        assert_eq!(mhz_short(66_440_000), "66.44");
    }

    #[test]
    fn pieces_cover_every_channel_away_from_dc() {
        let grid = BandPlan::of(ScanBand::Europe, (0.0, 0.0, 0.0)).grid();
        for span in [250_000.0, 2_000_000.0, 10_000_000.0] {
            let p = pieces(&grid, span);
            assert!(
                grid.iter().all(|f| p.iter().any(|c| covers(*c, span, *f))),
                "{span}"
            );
            if span == 10_000_000.0 {
                assert!(p.len() <= 4, "{p:?}");
            }
        }
    }

    #[test]
    fn stations_are_the_peaks_over_the_threshold() {
        let (center, span, n) = (100_000_000u64, 2_000_000.0, 2000usize);
        // noise at -100 dB; a station at 100.3 MHz, ±75 kHz wide; a weaker
        // one at 99.5
        let frame: Vec<f32> = (0..n)
            .map(|i| {
                let hz = center as f64 + (i as f64 / n as f64 - 0.5) * span;
                if (hz - 100_300_000.0).abs() < 75_000.0 {
                    -60.0
                } else if (hz - 99_500_000.0).abs() < 75_000.0 {
                    -95.0
                } else {
                    -100.0
                }
            })
            .collect();
        let grid = BandPlan::of(ScanBand::Europe, (0.0, 0.0, 0.0)).grid();
        let s = stations(&frame, center, span, &grid, 12.0, false);
        assert_eq!(s.len(), 1, "{s:?}");
        assert_eq!(s[0].0, 100_300_000);
        assert!(s[0].1 > 30.0);
        let s = stations(&frame, center, span, &grid, 3.0, false);
        assert_eq!(
            s.iter().map(|x| x.0).collect::<Vec<_>>(),
            [99_500_000, 100_300_000]
        );
    }

    #[test]
    fn the_table_is_markdown() {
        let f = Found {
            freq_hz: 102_600_000,
            level_db: 31.6,
            pi: Some(0x5201),
            name: "LRT".into(),
            pty: 1,
            quality: 0.97,
            stereo: true,
            rt: "Žinios".into(),
            ..Found::default()
        };
        let md = markdown("87.5–108.0 MHz", (1_796_992_800.0, 120), &[f]);
        assert_eq!(md[0], "# FM band scan 87.5–108.0 MHz");
        assert_eq!(
            md[2],
            "2026-12-11T12:40:00Z / 2026-12-11 14:40:00+02:00 · 1 stations, 1 with RDS"
        );
        assert_eq!(
            md[6],
            "| 102.6 | LRT | 5201 | News | 97% | +32 dB | yes | Žinios |"
        );
    }
}
