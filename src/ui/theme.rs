//! Color themes (pure) and the theme registry.
//!
//! A `Theme` maps semantic UI roles to concrete colors so the renderer never
//! hardcodes a color. Since 0.4.9 (spec 29) it is put together from three
//! independently chosen parts: the UI theme, the waterfall colors and the
//! bandplan colors, each defined in its own external JSON file (see
//! `theme_spec`). The shipped ones are also embedded via `include_str!` as
//! the always-available fallback. The `ThemeRegistry` holds the available
//! parts by name (embedded built-ins plus any discovered on disk) and the
//! choices; a waterfall or bandplan choice of "System" follows the UI theme
//! (the part of the same name).

use ratatui::style::{Color, Modifier, Style};

use super::theme_spec::{BandplanSpec, ThemeSpec, WaterfallSpec};

/// Embedded copies of the shipped themes. These are the same JSON files that
/// live in `assets/themes/` for packaging and user reference; embedding them
/// guarantees the app always has them even with no files on disk.
pub const EMBEDDED_DEFAULT: &str = include_str!("../../assets/themes/default.json");
pub const EMBEDDED_RETRO: &str = include_str!("../../assets/themes/retro.json");
pub const EMBEDDED_CANDY: &str = include_str!("../../assets/themes/candy.json");
pub const EMBEDDED_IRON: &str = include_str!("../../assets/themes/iron.json");
pub const EMBEDDED_LIGHT_BLUE: &str = include_str!("../../assets/themes/light-blue.json");
pub const EMBEDDED_WATERFALLS: [&str; 5] = [
    include_str!("../../assets/themes/default.waterfall.json"),
    include_str!("../../assets/themes/retro.waterfall.json"),
    include_str!("../../assets/themes/candy.waterfall.json"),
    include_str!("../../assets/themes/iron.waterfall.json"),
    include_str!("../../assets/themes/light-blue.waterfall.json"),
];
pub const EMBEDDED_BANDPLANS: [&str; 5] = [
    include_str!("../../assets/themes/default.bandplan.json"),
    include_str!("../../assets/themes/retro.bandplan.json"),
    include_str!("../../assets/themes/candy.bandplan.json"),
    include_str!("../../assets/themes/iron.bandplan.json"),
    include_str!("../../assets/themes/light-blue.bandplan.json"),
];

/// The label of a waterfall or bandplan choice that follows the UI theme.
pub const SYSTEM: &str = "System";

/// Bandplan colors by band type: `(type, fill, edge)`. The fill is the band's
/// background, the edge its boundary marks; the name is drawn in `text`.
#[derive(Debug, Clone, PartialEq)]
pub struct BandColors {
    pub text: Color,
    pub types: Vec<(String, Color, Color)>,
    /// (fill, edge) of a type not listed.
    pub other: (Color, Color),
}

impl Default for BandColors {
    fn default() -> Self {
        Self {
            text: Color::White,
            types: Vec::new(),
            other: (Color::Rgb(0x64, 0x64, 0x64), Color::White),
        }
    }
}

impl BandColors {
    /// (fill, edge) of a band type.
    pub fn of(&self, kind: &str) -> (Color, Color) {
        self.types
            .iter()
            .find(|(k, _, _)| k == kind)
            .map_or(self.other, |(_, f, e)| (*f, *e))
    }
}

/// Named waterfall colors (`*.waterfall.json`).
#[derive(Debug, Clone, PartialEq)]
pub struct WaterfallTheme {
    pub name: String,
    pub stops: Vec<(u8, u8, u8)>,
}

/// Named bandplan colors (`*.bandplan.json`).
#[derive(Debug, Clone, PartialEq)]
pub struct BandplanTheme {
    pub name: String,
    pub colors: BandColors,
}

/// Concrete colors for all UI roles.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    /// Human-readable name (from the JSON `name` field).
    pub name: String,
    /// Background of the whole application. `Color::Reset` (the default) is
    /// the terminal's own, so a transparent terminal shows through.
    pub background: Color,
    pub text: Color,
    pub dim: Color,
    pub accent: Color,
    pub border: Color,
    pub border_focused: Color,
    /// Field-state: not selected.
    pub field_idle: Color,
    /// Field-state: selected (cursor on it, not editing).
    pub field_selected: Color,
    /// Field-state: editing (foreground + background).
    pub editing_fg: Color,
    pub editing_bg: Color,
    /// OFF note on disabled spectrum/waterfall.
    pub off_note: Color,
    /// Waterfall gradient color stops (low power -> high power). Any length.
    /// The spectrum trace takes the top stop. From the chosen waterfall
    /// colors.
    pub waterfall: Vec<(u8, u8, u8)>,
    /// From the chosen bandplan colors.
    pub bandplan: BandColors,
}

fn embedded_waterfalls() -> Vec<WaterfallTheme> {
    EMBEDDED_WATERFALLS
        .iter()
        .map(|s| {
            WaterfallSpec::from_json(s)
                .and_then(|w| w.to_waterfall())
                .expect("embedded waterfall colors must be valid")
        })
        .collect()
}

fn embedded_bandplans() -> Vec<BandplanTheme> {
    EMBEDDED_BANDPLANS
        .iter()
        .map(|s| {
            BandplanSpec::from_json(s)
                .and_then(|b| b.to_bandplan())
                .expect("embedded bandplan colors must be valid")
        })
        .collect()
}

/// The embedded waterfall colors and bandplan colors (always available).
pub fn builtin_parts() -> (Vec<WaterfallTheme>, Vec<BandplanTheme>) {
    (embedded_waterfalls(), embedded_bandplans())
}

/// The embedded UI themes (always available).
pub fn builtin_ui() -> Vec<Theme> {
    [
        EMBEDDED_DEFAULT,
        EMBEDDED_RETRO,
        EMBEDDED_CANDY,
        EMBEDDED_IRON,
        EMBEDDED_LIGHT_BLUE,
    ]
    .iter()
    .map(|s| {
        ThemeSpec::from_json(s)
            .and_then(|t| t.to_theme())
            .expect("embedded theme must be valid")
    })
    .collect()
}

impl Theme {
    /// The embedded Default theme (always available).
    pub fn builtin_default() -> Self {
        ThemeRegistry::builtin_only().current()
    }

    /// The embedded Retro terminal theme (always available).
    pub fn builtin_retro() -> Self {
        let mut r = ThemeRegistry::builtin_only();
        r.select_by_name("Retro terminal");
        r.current()
    }

    /// Border style for a region, highlighted when focused.
    pub fn border_style(&self, focused: bool) -> Style {
        Style::default().fg(if focused {
            self.border_focused
        } else {
            self.border
        })
    }

    /// Primary text style.
    pub fn text_style(&self) -> Style {
        Style::default().fg(self.text)
    }

    /// Dim/secondary text style.
    pub fn dim_style(&self) -> Style {
        Style::default().fg(self.dim)
    }

    /// Style for the OFF note on a disabled display area.
    pub fn off_style(&self) -> Style {
        Style::default().fg(self.off_note).bg(self.background)
    }

    /// Style for a field in the idle / selected / editing states.
    pub fn field_style(&self, selected: bool, editing: bool) -> Style {
        if editing {
            Style::default().fg(self.editing_fg).bg(self.editing_bg)
        } else if selected {
            Style::default().fg(self.field_selected)
        } else {
            Style::default().fg(self.field_idle)
        }
    }

    /// Style for a single highlighted frequency digit while editing:
    /// black text on white (per spec), independent of theme tint.
    pub fn digit_highlight_style(&self) -> Style {
        Style::default()
            .fg(Color::Black)
            .bg(Color::White)
            .add_modifier(Modifier::BOLD)
    }

    /// Sample the waterfall gradient at `t` in [0,1], linearly interpolating
    /// between the RGB stops (same approach as SDR++). Works for any number of
    /// stops (2..N).
    pub fn waterfall_color(&self, t: f32) -> (u8, u8, u8) {
        let stops = &self.waterfall;
        if stops.is_empty() {
            return (0, 0, 0);
        }
        if stops.len() == 1 {
            return stops[0];
        }
        let t = t.clamp(0.0, 1.0);
        let scaled = t * (stops.len() - 1) as f32;
        let i = scaled.floor() as usize;
        if i >= stops.len() - 1 {
            return stops[stops.len() - 1];
        }
        let frac = scaled - i as f32;
        let (r0, g0, b0) = stops[i];
        let (r1, g1, b1) = stops[i + 1];
        let lerp = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * frac).round() as u8;
        (lerp(r0, r1), lerp(g0, g1), lerp(b0, b1))
    }
}

/// The available UI themes, waterfall colors and bandplan colors, in
/// display order, with the choices. A waterfall or bandplan choice of `None`
/// is "System": the part named like the UI theme.
#[derive(Debug, Clone, PartialEq)]
pub struct ThemeRegistry {
    themes: Vec<Theme>,
    selected: usize,
    waterfalls: Vec<WaterfallTheme>,
    waterfall: Option<usize>,
    bandplans: Vec<BandplanTheme>,
    bandplan: Option<usize>,
}

impl Default for ThemeRegistry {
    fn default() -> Self {
        Self::builtin_only()
    }
}

/// Keep the first of each name.
fn dedup_by<T>(items: Vec<T>, name: impl Fn(&T) -> &str) -> Vec<T> {
    let mut out: Vec<T> = Vec::new();
    for t in items {
        if !out.iter().any(|e| name(e) == name(&t)) {
            out.push(t);
        }
    }
    out
}

/// Step a `None`-is-System choice over `n` items.
fn step_choice(cur: Option<usize>, n: usize, delta: i32) -> Option<usize> {
    // Positions: 0 = System, 1..=n the items.
    let len = n as i32 + 1;
    let pos = cur.map_or(0, |i| i as i32 + 1);
    let next = (pos + delta).rem_euclid(len);
    (next > 0).then(|| next as usize - 1)
}

impl ThemeRegistry {
    /// A registry containing only the embedded built-ins.
    pub fn builtin_only() -> Self {
        let (w, b) = builtin_parts();
        Self::from_parts(builtin_ui(), w, b)
    }

    /// Build a registry from an explicit list of UI themes (only the
    /// embedded waterfall and bandplan colors).
    pub fn from_themes(themes: Vec<Theme>) -> Self {
        let (w, b) = builtin_parts();
        Self::from_parts(themes, w, b)
    }

    /// Build a registry from the three lists (disk ones first, then the
    /// built-ins). De-duplicates by name, keeping the first occurrence, so a
    /// user file overrides a built-in of the same name.
    pub fn from_parts(
        themes: Vec<Theme>,
        waterfalls: Vec<WaterfallTheme>,
        bandplans: Vec<BandplanTheme>,
    ) -> Self {
        let mut themes = dedup_by(themes, |t| &t.name);
        if themes.is_empty() {
            themes = builtin_ui();
        }
        let (bw, bb) = builtin_parts();
        let mut waterfalls = dedup_by(waterfalls, |t| &t.name);
        if waterfalls.is_empty() {
            waterfalls = bw;
        }
        let mut bandplans = dedup_by(bandplans, |t| &t.name);
        if bandplans.is_empty() {
            bandplans = bb;
        }
        Self {
            themes,
            selected: 0,
            waterfalls,
            waterfall: None,
            bandplans,
            bandplan: None,
        }
    }

    /// The names of all available UI themes, in order.
    // Used by tests and the theme-selector UI / persistence.
    #[allow(dead_code)]
    pub fn names(&self) -> Vec<String> {
        self.themes.iter().map(|t| t.name.clone()).collect()
    }

    /// The names of the waterfall colors, in order (without "System").
    #[allow(dead_code)]
    pub fn waterfall_names(&self) -> Vec<String> {
        self.waterfalls.iter().map(|t| t.name.clone()).collect()
    }

    /// The names of the bandplan colors, in order (without "System").
    #[allow(dead_code)]
    pub fn bandplan_names(&self) -> Vec<String> {
        self.bandplans.iter().map(|t| t.name.clone()).collect()
    }

    /// The selected UI theme's name.
    pub fn ui_name(&self) -> &str {
        &self.themes[self.selected].name
    }

    /// The waterfall colors in effect: the chosen ones, or for "System" the
    /// ones named like the UI theme (else an old theme file's own gradient,
    /// else the first).
    fn waterfall_stops(&self) -> Vec<(u8, u8, u8)> {
        if let Some(w) = self.waterfall.and_then(|i| self.waterfalls.get(i)) {
            return w.stops.clone();
        }
        let ui = &self.themes[self.selected];
        if let Some(w) = self.waterfalls.iter().find(|w| w.name == ui.name) {
            return w.stops.clone();
        }
        if !ui.waterfall.is_empty() {
            return ui.waterfall.clone();
        }
        self.waterfalls[0].stops.clone()
    }

    /// The bandplan colors in effect, as `waterfall_stops`.
    fn band_colors(&self) -> BandColors {
        if let Some(b) = self.bandplan.and_then(|i| self.bandplans.get(i)) {
            return b.colors.clone();
        }
        let ui = self.ui_name();
        self.bandplans
            .iter()
            .find(|b| b.name == ui)
            .or_else(|| self.bandplans.iter().find(|b| b.name == "Default"))
            .unwrap_or(&self.bandplans[0])
            .colors
            .clone()
    }

    /// The current theme: the selected UI theme with the waterfall and
    /// bandplan colors in effect.
    pub fn current(&self) -> Theme {
        let mut t = self.themes[self.selected].clone();
        t.waterfall = self.waterfall_stops();
        t.bandplan = self.band_colors();
        t
    }

    /// Advance to the next UI theme (wraps).
    pub fn cycle(&mut self) {
        if !self.themes.is_empty() {
            self.selected = (self.selected + 1) % self.themes.len();
        }
    }

    /// Select a UI theme by name; returns true if found.
    pub fn select_by_name(&mut self, name: &str) -> bool {
        if let Some(i) = self.themes.iter().position(|t| t.name == name) {
            self.selected = i;
            true
        } else {
            false
        }
    }

    /// The waterfall choice's label: "System" or a name.
    pub fn waterfall_label(&self) -> &str {
        self.waterfall
            .and_then(|i| self.waterfalls.get(i))
            .map_or(SYSTEM, |w| w.name.as_str())
    }

    /// The bandplan colors choice's label: "System" or a name.
    pub fn bandplan_label(&self) -> &str {
        self.bandplan
            .and_then(|i| self.bandplans.get(i))
            .map_or(SYSTEM, |b| b.name.as_str())
    }

    /// The waterfall choice for persistence (`None` = System).
    pub fn waterfall_choice(&self) -> Option<String> {
        self.waterfall
            .and_then(|i| self.waterfalls.get(i))
            .map(|w| w.name.clone())
    }

    /// The bandplan colors choice for persistence (`None` = System).
    pub fn bandplan_choice(&self) -> Option<String> {
        self.bandplan
            .and_then(|i| self.bandplans.get(i))
            .map(|b| b.name.clone())
    }

    /// Step the waterfall choice: System, then each by name (wraps).
    pub fn step_waterfall(&mut self, delta: i32) {
        self.waterfall = step_choice(self.waterfall, self.waterfalls.len(), delta);
    }

    /// Step the bandplan colors choice, as `step_waterfall`.
    pub fn step_bandplan(&mut self, delta: i32) {
        self.bandplan = step_choice(self.bandplan, self.bandplans.len(), delta);
    }

    /// Choose waterfall colors by name (`None` or an unknown name: System).
    pub fn select_waterfall(&mut self, name: Option<&str>) -> bool {
        self.waterfall = name.and_then(|n| self.waterfalls.iter().position(|w| w.name == n));
        name.is_none() || self.waterfall.is_some()
    }

    /// Choose bandplan colors by name (`None` or an unknown name: System).
    pub fn select_bandplan(&mut self, name: Option<&str>) -> bool {
        self.bandplan = name.and_then(|n| self.bandplans.iter().position(|b| b.name == n));
        name.is_none() || self.bandplan.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_builtins_parse() {
        let d = Theme::builtin_default();
        assert_eq!(d.name, "Default");
        let r = Theme::builtin_retro();
        assert_eq!(r.name, "Retro terminal");
    }

    #[test]
    fn retro_waterfall_keeps_zalias_stops() {
        let t = Theme::builtin_retro();
        assert_eq!(
            t.waterfall,
            vec![(0, 0, 0), (0, 0x50, 0), (0, 0xFF, 0), (0xFF, 0xFF, 0)],
            "retro waterfall keeps authentic SDR++ Zalias stops"
        );
    }

    #[test]
    fn retro_ui_green_is_readable() {
        let t = Theme::builtin_retro();
        if let Color::Rgb(_, g, _) = t.field_idle {
            assert!(g > 0x50, "idle green lightened above raw Zalias dark green");
        } else {
            panic!("retro field_idle should be an RGB green");
        }
    }

    #[test]
    fn field_style_reflects_state() {
        let t = Theme::builtin_retro();
        let idle = t.field_style(false, false);
        let editing = t.field_style(true, true);
        assert_eq!(idle.fg, Some(t.field_idle));
        assert_eq!(editing.fg, Some(t.editing_fg));
        assert_eq!(editing.bg, Some(t.editing_bg));
    }

    #[test]
    fn digit_highlight_is_black_on_white() {
        let t = Theme::builtin_default();
        let s = t.digit_highlight_style();
        assert_eq!(s.fg, Some(Color::Black));
        assert_eq!(s.bg, Some(Color::White));
    }

    #[test]
    fn registry_cycles_and_selects_by_name() {
        let mut reg = ThemeRegistry::builtin_only();
        assert_eq!(reg.current().name, "Default");
        reg.cycle();
        assert_eq!(reg.current().name, "Retro terminal");
        reg.cycle();
        assert_eq!(reg.current().name, "Candy");
        reg.cycle();
        assert_eq!(reg.current().name, "Iron");
        reg.cycle();
        assert_eq!(reg.current().name, "Light Blue");
        reg.cycle();
        assert_eq!(reg.current().name, "Default", "wraps");
        assert!(reg.select_by_name("Retro terminal"));
        assert_eq!(reg.current().name, "Retro terminal");
        assert!(!reg.select_by_name("Nonexistent"));
    }

    #[test]
    fn registry_dedups_by_name() {
        let reg = ThemeRegistry::from_themes(vec![
            Theme::builtin_default(),
            Theme::builtin_retro(),
            Theme::builtin_default(),
        ]);
        assert_eq!(reg.names(), vec!["Default", "Retro terminal"]);
    }

    #[test]
    fn system_parts_follow_the_ui_theme() {
        let mut reg = ThemeRegistry::builtin_only();
        assert!(reg.select_by_name("Candy"));
        let t = reg.current();
        assert_eq!(t.name, "Candy");
        assert_eq!(
            t.waterfall.last(),
            Some(&(0xFF, 0x8A, 0x7A)),
            "Candy waterfall"
        );
        // Candy's bandplan colors are SDR++'s defaults at its opacity (100).
        assert_eq!(
            t.bandplan.of("amateur"),
            (Color::Rgb(100, 0, 0), Color::Rgb(255, 0, 0))
        );
        assert_eq!(
            t.bandplan.of("satellite").1,
            Color::Rgb(255, 255, 255),
            "SDR++: white"
        );
        assert_eq!(reg.waterfall_label(), SYSTEM);
        assert_eq!(reg.bandplan_label(), SYSTEM);
    }

    #[test]
    fn iron_is_a_full_theme_with_its_own_parts() {
        let mut reg = ThemeRegistry::builtin_only();
        assert!(reg.select_by_name("Iron"));
        let t = reg.current();
        assert_eq!(t.name, "Iron");
        assert_eq!(
            t.waterfall.last(),
            Some(&(0xFF, 0xFF, 0xFF)),
            "Iron waterfall"
        );
        assert_eq!(
            t.bandplan.of("amateur").1,
            Color::Rgb(0xF0, 0x4A, 0x1C),
            "Iron bandplan"
        );
        assert!(reg.bandplan_names().contains(&"Iron".to_string()));
    }

    #[test]
    fn light_blue_is_white_with_a_magenta_accent() {
        let mut reg = ThemeRegistry::builtin_only();
        assert!(reg.select_by_name("Light Blue"));
        let t = reg.current();
        assert_eq!(t.background, Color::Rgb(255, 255, 255));
        assert_eq!(t.accent, Color::Rgb(0xB5, 0x17, 0x9E));
        assert_eq!(t.border_focused, t.accent, "selected frames use the accent");
        assert_eq!(
            t.waterfall.first(),
            Some(&(255, 255, 255)),
            "white when quiet"
        );
        assert_eq!(t.waterfall.last(), Some(&(0x06, 0x1A, 0x5C)), "deep blue");
        assert_eq!(t.bandplan.text, Color::Rgb(0x0B, 0x2F, 0x8A));
    }

    #[test]
    fn parts_mix_independently() {
        let mut reg = ThemeRegistry::builtin_only();
        reg.select_by_name("Candy");
        assert!(reg.select_waterfall(Some("Retro terminal")));
        assert!(reg.select_bandplan(Some("Default")));
        let t = reg.current();
        assert_eq!(t.name, "Candy");
        assert_eq!(t.waterfall, Theme::builtin_retro().waterfall);
        assert_eq!(t.bandplan, Theme::builtin_default().bandplan);
        assert_eq!(reg.waterfall_choice().as_deref(), Some("Retro terminal"));
        // Unknown names fall back to System.
        assert!(!reg.select_waterfall(Some("Nope")));
        assert_eq!(reg.waterfall_choice(), None);
    }

    #[test]
    fn stepping_a_part_passes_through_system() {
        let mut reg = ThemeRegistry::builtin_only();
        let n = reg.waterfall_names().len();
        assert!(reg.waterfall_names().contains(&"Iron".to_string()));
        reg.step_waterfall(1);
        assert_eq!(reg.waterfall_label(), reg.waterfall_names()[0]);
        reg.step_waterfall(-1);
        assert_eq!(reg.waterfall_label(), SYSTEM);
        reg.step_waterfall(-1);
        assert_eq!(reg.waterfall_label(), reg.waterfall_names()[n - 1], "wraps");
        reg.step_bandplan(1);
        assert_eq!(reg.bandplan_label(), "Default");
    }

    #[test]
    fn an_old_theme_keeps_its_own_waterfall() {
        let old = r##"{
            "name": "Old", "text": "#FFFFFF", "dim": "#808080", "accent": "#FFFF00",
            "border": "#808080", "border_focused": "#FFFF00",
            "field_idle": "#808080", "field_selected": "#FFFFFF",
            "editing_fg": "#000000", "editing_bg": "#FFFF00",
            "off_note": "#808080", "spectrum": "#00FFFF",
            "waterfall": ["#000000", "#123456"]
        }"##;
        let t = ThemeSpec::from_json(old).unwrap().to_theme().unwrap();
        let mut reg = ThemeRegistry::from_themes(vec![t]);
        reg.select_by_name("Old");
        assert_eq!(reg.current().waterfall, vec![(0, 0, 0), (0x12, 0x34, 0x56)]);
    }
}
