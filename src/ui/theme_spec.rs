//! JSON theme specification and parsing (pure).
//!
//! Step 3.6a, split in 0.4.9 (spec 29). A theme comes in three independent
//! parts, each its own JSON file with a readable `name`:
//! - the UI theme (`candy.json`): hex color strings for each UI role;
//! - the waterfall colors (`candy.waterfall.json`): a `waterfall` array of
//!   hex color stops of any length (2..~20, not fixed to four);
//! - the bandplan colors (`candy.bandplan.json`): a color per band type.
//!
//! A UI theme written before 0.4.9 still carries its `waterfall` (and an
//! unused `spectrum`); the waterfall is then also offered as waterfall colors
//! of the theme's name. Hex parsing is `#RRGGBB` (with or without the `#`).

use std::collections::BTreeMap;

use ratatui::style::Color;
use serde::{Deserialize, Serialize};

use super::theme::{BandColors, BandplanTheme, Theme, WaterfallTheme};

/// Error parsing a theme document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeParseError {
    Json(String),
    Color { field: String, value: String },
}

impl std::fmt::Display for ThemeParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ThemeParseError::Json(m) => write!(f, "theme JSON error: {m}"),
            ThemeParseError::Color { field, value } => {
                write!(f, "invalid color in '{field}': '{value}'")
            }
        }
    }
}

impl std::error::Error for ThemeParseError {}

/// Parse a `#RRGGBB` (or `RRGGBB`) hex string into an `(r, g, b)` triple.
pub fn parse_hex_rgb(s: &str) -> Option<(u8, u8, u8)> {
    let h = s.strip_prefix('#').unwrap_or(s);
    if h.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&h[0..2], 16).ok()?;
    let g = u8::from_str_radix(&h[2..4], 16).ok()?;
    let b = u8::from_str_radix(&h[4..6], 16).ok()?;
    Some((r, g, b))
}

fn color(field: &str, s: &str) -> Result<Color, ThemeParseError> {
    parse_hex_rgb(s)
        .map(|(r, g, b)| Color::Rgb(r, g, b))
        .ok_or_else(|| ThemeParseError::Color {
            field: field.to_string(),
            value: s.to_string(),
        })
}

fn default_ui_background() -> String {
    "default".into()
}

/// The application background: a hex color, or `default` (also `none`,
/// `transparent`) for the terminal's own background, which shows through when
/// the terminal emulator itself is transparent.
fn background(s: &str) -> Result<Color, ThemeParseError> {
    match s.trim().to_ascii_lowercase().as_str() {
        "default" | "none" | "transparent" | "" => Ok(Color::Reset),
        _ => color("background", s),
    }
}

/// Serde form of a theme file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThemeSpec {
    /// Human-readable name shown in the theme selector.
    pub name: String,
    /// The background of the whole application. Optional: the terminal's own
    /// when absent.
    #[serde(default = "default_ui_background")]
    pub background: String,
    pub text: String,
    pub dim: String,
    pub accent: String,
    pub border: String,
    pub border_focused: String,
    pub field_idle: String,
    pub field_selected: String,
    pub editing_fg: String,
    pub editing_bg: String,
    pub off_note: String,
    /// Before 0.4.9 a theme carried its waterfall (and an unused spectrum
    /// color): still read, never written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spectrum: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waterfall: Option<Vec<String>>,
}

/// Parse waterfall stops, naming the bad one.
fn stops(list: &[String]) -> Result<Vec<(u8, u8, u8)>, ThemeParseError> {
    list.iter()
        .enumerate()
        .map(|(i, stop)| {
            parse_hex_rgb(stop).ok_or_else(|| ThemeParseError::Color {
                field: format!("waterfall[{i}]"),
                value: stop.clone(),
            })
        })
        .collect()
}

impl ThemeSpec {
    /// Parse a theme from a JSON string.
    pub fn from_json(s: &str) -> Result<Self, ThemeParseError> {
        serde_json::from_str(s).map_err(|e| ThemeParseError::Json(e.to_string()))
    }

    /// Serialize to pretty JSON (used to write the shipped files / scaffolds).
    // Used by tests and by theme-file scaffolding.
    #[allow(dead_code)]
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// The waterfall colors an old (pre-0.4.9) theme file carries.
    pub fn legacy_waterfall(&self) -> Result<Option<WaterfallTheme>, ThemeParseError> {
        match &self.waterfall {
            Some(list) if !list.is_empty() => Ok(Some(WaterfallTheme {
                name: self.name.clone(),
                stops: stops(list)?,
            })),
            _ => Ok(None),
        }
    }

    /// Convert into the runtime `Theme`, validating every color. Its
    /// waterfall and bandplan colors are filled in by the registry, from the
    /// selected waterfall and bandplan themes.
    pub fn to_theme(&self) -> Result<Theme, ThemeParseError> {
        let waterfall = match &self.waterfall {
            Some(list) => stops(list)?,
            None => Vec::new(),
        };
        Ok(Theme {
            name: self.name.clone(),
            background: background(&self.background)?,
            text: color("text", &self.text)?,
            dim: color("dim", &self.dim)?,
            accent: color("accent", &self.accent)?,
            border: color("border", &self.border)?,
            border_focused: color("border_focused", &self.border_focused)?,
            field_idle: color("field_idle", &self.field_idle)?,
            field_selected: color("field_selected", &self.field_selected)?,
            editing_fg: color("editing_fg", &self.editing_fg)?,
            editing_bg: color("editing_bg", &self.editing_bg)?,
            off_note: color("off_note", &self.off_note)?,
            waterfall,
            bandplan: BandColors::default(),
        })
    }
}

/// Serde form of a waterfall colors file (`*.waterfall.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaterfallSpec {
    pub name: String,
    /// Gradient color stops, low power -> high power. Any length >= 1.
    pub waterfall: Vec<String>,
}

impl WaterfallSpec {
    pub fn from_json(s: &str) -> Result<Self, ThemeParseError> {
        serde_json::from_str(s).map_err(|e| ThemeParseError::Json(e.to_string()))
    }

    pub fn to_waterfall(&self) -> Result<WaterfallTheme, ThemeParseError> {
        if self.waterfall.is_empty() {
            return Err(ThemeParseError::Json("waterfall has no colors".into()));
        }
        Ok(WaterfallTheme {
            name: self.name.clone(),
            stops: stops(&self.waterfall)?,
        })
    }
}

fn default_opacity() -> u8 {
    100
}

fn default_background() -> String {
    "#000000".into()
}

/// Serde form of a bandplan colors file (`*.bandplan.json`). Like SDR++'s
/// `bandColors`: one color per band type. A band is filled with its color
/// laid over `background` at `opacity` (0..255; SDR++ uses 100), its edges
/// are drawn in the color itself and its name in `text`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BandplanSpec {
    pub name: String,
    pub text: String,
    #[serde(default = "default_background")]
    pub background: String,
    #[serde(default = "default_opacity")]
    pub opacity: u8,
    /// The color of a type not in `types` (SDR++: white).
    pub other: String,
    pub types: BTreeMap<String, String>,
}

/// `fg` laid over `bg` at `alpha` (0..255).
pub fn blend(fg: (u8, u8, u8), bg: (u8, u8, u8), alpha: u8) -> (u8, u8, u8) {
    let a = f32::from(alpha) / 255.0;
    let mix = |f: u8, b: u8| (f32::from(f) * a + f32::from(b) * (1.0 - a)).round() as u8;
    (mix(fg.0, bg.0), mix(fg.1, bg.1), mix(fg.2, bg.2))
}

impl BandplanSpec {
    pub fn from_json(s: &str) -> Result<Self, ThemeParseError> {
        serde_json::from_str(s).map_err(|e| ThemeParseError::Json(e.to_string()))
    }

    pub fn to_bandplan(&self) -> Result<BandplanTheme, ThemeParseError> {
        let rgb = |field: &str, v: &str| {
            parse_hex_rgb(v).ok_or_else(|| ThemeParseError::Color {
                field: field.to_string(),
                value: v.to_string(),
            })
        };
        let bg = rgb("background", &self.background)?;
        let pair = |field: &str, v: &str| -> Result<(Color, Color), ThemeParseError> {
            let c = rgb(field, v)?;
            let (r, g, b) = blend(c, bg, self.opacity);
            Ok((Color::Rgb(r, g, b), Color::Rgb(c.0, c.1, c.2)))
        };
        let mut types = Vec::with_capacity(self.types.len());
        for (k, v) in &self.types {
            let (fill, edge) = pair(&format!("types.{k}"), v)?;
            types.push((k.clone(), fill, edge));
        }
        Ok(BandplanTheme {
            name: self.name.clone(),
            colors: BandColors {
                text: color("text", &self.text)?,
                types,
                other: pair("other", &self.other)?,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_defaults_to_the_terminals_and_can_be_set() {
        let base = |extra: &str| {
            format!(
                r##"{{"name": "T", {extra} "text": "#000000", "dim": "#404040", "accent": "#0000FF",
                "border": "#404040", "border_focused": "#0000FF", "field_idle": "#404040",
                "field_selected": "#000000", "editing_fg": "#FFFFFF", "editing_bg": "#0000FF",
                "off_note": "#808080"}}"##
            )
        };
        let t = ThemeSpec::from_json(&base("")).unwrap().to_theme().unwrap();
        assert_eq!(t.background, Color::Reset, "the terminal's when not set");
        let t = ThemeSpec::from_json(&base(r##""background": "#000000","##))
            .unwrap()
            .to_theme()
            .unwrap();
        assert_eq!(t.background, Color::Rgb(0, 0, 0));
        let t = ThemeSpec::from_json(&base(r##""background": "#FFFFFF","##))
            .unwrap()
            .to_theme()
            .unwrap();
        assert_eq!(t.background, Color::Rgb(255, 255, 255));
        let t = ThemeSpec::from_json(&base(r##""background": "transparent","##))
            .unwrap()
            .to_theme()
            .unwrap();
        assert_eq!(t.background, Color::Reset, "the terminal's own");
        let bad = ThemeSpec::from_json(&base(r##""background": "white","##)).unwrap();
        assert!(bad.to_theme().is_err());
    }

    #[test]
    fn parses_hex_with_and_without_hash() {
        assert_eq!(parse_hex_rgb("#66FF66"), Some((0x66, 0xFF, 0x66)));
        assert_eq!(parse_hex_rgb("309030"), Some((0x30, 0x90, 0x30)));
        assert_eq!(parse_hex_rgb("#000000"), Some((0, 0, 0)));
    }

    #[test]
    fn rejects_bad_hex() {
        assert_eq!(parse_hex_rgb("#12345"), None, "too short");
        assert_eq!(parse_hex_rgb("#GGGGGG"), None, "non-hex");
        assert_eq!(parse_hex_rgb(""), None);
    }

    #[test]
    fn parses_a_full_theme_json() {
        let json = r##"{
            "name": "Test Theme",
            "text": "#66FF66",
            "dim": "#309030",
            "accent": "#FFFF33",
            "border": "#309030",
            "border_focused": "#66FF66",
            "field_idle": "#309030",
            "field_selected": "#66FF66",
            "editing_fg": "#000000",
            "editing_bg": "#FFFF33",
            "off_note": "#309030",
            "spectrum": "#66FF66",
            "waterfall": ["#000000", "#005000", "#00FF00", "#FFFF00"]
        }"##;
        let spec = ThemeSpec::from_json(json).expect("parse");
        assert_eq!(spec.name, "Test Theme");
        let theme = spec.to_theme().expect("convert");
        assert_eq!(theme.name, "Test Theme");
        assert_eq!(theme.text, Color::Rgb(0x66, 0xFF, 0x66));
        assert_eq!(theme.waterfall.len(), 4);
        assert_eq!(theme.waterfall[1], (0, 0x50, 0));
    }

    #[test]
    fn waterfall_accepts_arbitrary_stop_count() {
        // Six stops, not four: the gradient must not be fixed-length.
        let json = r##"{
            "name": "Six Stop",
            "text": "#FFFFFF", "dim": "#808080", "accent": "#FFFF00",
            "border": "#808080", "border_focused": "#FFFF00",
            "field_idle": "#808080", "field_selected": "#FFFFFF",
            "editing_fg": "#000000", "editing_bg": "#FFFF00",
            "off_note": "#808080", "spectrum": "#00FFFF",
            "waterfall": ["#000000","#101030","#2060A0","#20C0C0","#FFFF00","#FF0000"]
        }"##;
        let theme = ThemeSpec::from_json(json).unwrap().to_theme().unwrap();
        assert_eq!(theme.waterfall.len(), 6, "arbitrary stop count supported");
        // Sampler still spans the full range.
        assert_eq!(theme.waterfall_color(0.0), (0, 0, 0));
        assert_eq!(theme.waterfall_color(1.0), (0xFF, 0, 0));
    }

    #[test]
    fn invalid_color_reports_field() {
        let json = r##"{
            "name": "Bad",
            "text": "nope",
            "dim": "#309030", "accent": "#FFFF33",
            "border": "#309030", "border_focused": "#66FF66",
            "field_idle": "#309030", "field_selected": "#66FF66",
            "editing_fg": "#000000", "editing_bg": "#FFFF33",
            "off_note": "#309030", "spectrum": "#66FF66",
            "waterfall": ["#000000"]
        }"##;
        let err = ThemeSpec::from_json(json).unwrap().to_theme().unwrap_err();
        assert_eq!(
            err,
            ThemeParseError::Color {
                field: "text".into(),
                value: "nope".into()
            }
        );
    }

    #[test]
    fn round_trips_through_json() {
        let json = r##"{
            "name": "RT",
            "text": "#66FF66", "dim": "#309030", "accent": "#FFFF33",
            "border": "#309030", "border_focused": "#66FF66",
            "field_idle": "#309030", "field_selected": "#66FF66",
            "editing_fg": "#000000", "editing_bg": "#FFFF33",
            "off_note": "#309030", "spectrum": "#66FF66",
            "waterfall": ["#000000","#00FF00"]
        }"##;
        let spec = ThemeSpec::from_json(json).unwrap();
        let back = ThemeSpec::from_json(&spec.to_json()).unwrap();
        assert_eq!(spec, back);
    }
}
