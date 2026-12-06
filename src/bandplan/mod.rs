//! Bandplans (0.4.9, spec 29): named lists of frequency bands with a type,
//! in SDR++'s JSON format, drawn as one row at the bottom of the spectrum.
//!
//! Plans are loaded from a search path like the themes (`bandplans/` under
//! `$SHELLSDR_RESOURCE_DIR`, the user config dir, `assets/` and the system
//! dirs), the first of a name winning; the shipped `mixed.json` is also
//! embedded. `layout_row` lays the visible bands out on the plot columns:
//! overlapping bands do not write their names over each other (as SDR++
//! does) but list them in order in a row.

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// The shipped plan (SDR++'s `viskas.json`, renamed), always available.
pub const EMBEDDED_MIXED: &str = include_str!("../../assets/bandplans/mixed.json");

/// One band.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Band {
    pub name: String,
    /// `amateur`, `broadcast`, `marine`... (colored by the bandplan colors).
    #[serde(rename = "type")]
    pub kind: String,
    /// Edges in Hz.
    pub start: f64,
    pub end: f64,
}

/// A plan: SDR++'s bandplan file.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct BandPlan {
    pub name: String,
    #[serde(default)]
    pub country_name: String,
    #[serde(default)]
    pub country_code: String,
    #[serde(default)]
    pub author_name: String,
    #[serde(default)]
    pub author_url: String,
    pub bands: Vec<Band>,
}

impl BandPlan {
    pub fn from_json(s: &str) -> Result<Self, String> {
        serde_json::from_str(s).map_err(|e| e.to_string())
    }

    /// The embedded Mixed plan.
    pub fn embedded() -> Self {
        Self::from_json(EMBEDDED_MIXED).expect("embedded bandplan must be valid")
    }
}

/// The ordered bandplan search directories (as `theme_search_dirs`).
pub fn search_dirs(
    resource_env: Option<&Path>,
    os_config_dir: Option<&Path>,
    cwd: &Path,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(r) = resource_env {
        dirs.push(r.join("bandplans"));
    }
    if let Some(c) = os_config_dir {
        dirs.push(c.join("ShellSDR").join("bandplans"));
    }
    dirs.push(cwd.join("assets").join("bandplans"));
    dirs.push(PathBuf::from("/usr/local/share/shellsdr/bandplans"));
    dirs.push(PathBuf::from("/usr/share/shellsdr/bandplans"));
    dirs
}

/// Load the plans of the search dirs (each dir's files in name order), then
/// the embedded one; the first of a name wins. Returns (plans, errors).
pub fn load(dirs: &[PathBuf]) -> (Vec<BandPlan>, Vec<String>) {
    let mut plans: Vec<BandPlan> = Vec::new();
    let mut errors = Vec::new();
    let add = |p: BandPlan, plans: &mut Vec<BandPlan>| {
        if !plans.iter().any(|e| e.name == p.name) {
            plans.push(p);
        }
    };
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue; // a missing dir is not an error
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        paths.sort();
        for path in paths {
            match std::fs::read_to_string(&path)
                .map_err(|e| e.to_string())
                .and_then(|s| BandPlan::from_json(&s))
            {
                Ok(p) => add(p, &mut plans),
                Err(e) => errors.push(format!("{}: {e}", path.display())),
            }
        }
    }
    add(BandPlan::embedded(), &mut plans);
    (plans, errors)
}

/// What a plot column of the bandplan row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// No band here.
    Empty,
    /// Band `i`'s fill.
    Fill(usize),
    /// Band `i`'s lower or upper edge (on its fill).
    Start(usize),
    End(usize),
    /// A character of a name, on band `i`'s fill.
    Text(usize, char),
}

/// The separator between the names of overlapping bands.
pub const SEPARATOR: char = '│';

/// A visible band on the row: its index, columns and visible edges.
struct Placed {
    band: usize,
    a: usize,
    b: usize,
    start: f64,
    end: f64,
    start_vis: bool,
    end_vis: bool,
}

/// Lay `plan` out on `cols` plot columns showing `center_hz +/- span_hz/2`
/// (columns map as `spectrum::freq_to_col`). Narrower bands are drawn over
/// wider ones; each band's visible edges are marked; the names of a group of
/// overlapping bands are listed in order (by start), separated by
/// `SEPARATOR`, centered on the group, and cut with `…` when too long.
pub fn layout_row(plan: &BandPlan, center_hz: f64, span_hz: f64, cols: usize) -> Vec<Slot> {
    let mut row = vec![Slot::Empty; cols];
    if cols == 0 || span_hz <= 0.0 {
        return row;
    }
    let lower = center_hz - span_hz / 2.0;
    let upper = center_hz + span_hz / 2.0;
    let col = |f: f64| crate::ui::spectrum::freq_to_col(f - center_hz, span_hz, cols);
    let mut placed: Vec<Placed> = plan
        .bands
        .iter()
        .enumerate()
        .filter(|(_, b)| b.end >= lower && b.start <= upper && b.end > b.start)
        .map(|(i, b)| {
            let a = col(b.start.max(lower));
            Placed {
                band: i,
                a,
                b: col(b.end.min(upper)).max(a),
                start: b.start,
                end: b.end,
                start_vis: b.start > lower,
                end_vis: b.end < upper,
            }
        })
        .collect();

    // Fills, the widest first so a narrower band stays visible on top.
    let mut by_width: Vec<&Placed> = placed.iter().collect();
    by_width.sort_by(|x, y| (y.end - y.start).total_cmp(&(x.end - x.start)));
    for p in &by_width {
        row[p.a..=p.b].fill(Slot::Fill(p.band));
    }
    for p in &by_width {
        if p.start_vis {
            row[p.a] = Slot::Start(p.band);
        }
        if p.end_vis && p.b > p.a {
            row[p.b] = Slot::End(p.band);
        }
    }

    // Names, by groups of overlapping bands.
    placed.sort_by(|x, y| x.start.total_cmp(&y.start).then(x.end.total_cmp(&y.end)));
    let mut i = 0;
    while i < placed.len() {
        let mut j = i + 1;
        let mut reach = placed[i].end;
        while j < placed.len() && placed[j].start < reach {
            reach = reach.max(placed[j].end);
            j += 1;
        }
        let group = &placed[i..j];
        i = j;
        // The group's columns, inside its outer edge marks.
        let first = group.iter().map(|p| p.a).min().unwrap_or(0);
        let last = group.iter().map(|p| p.b).max().unwrap_or(0);
        let lo = first + usize::from(group.iter().any(|p| p.a == first && p.start_vis));
        let hi = last.saturating_sub(usize::from(group.iter().any(|p| p.b == last && p.end_vis)));
        if hi < lo {
            continue;
        }
        let room = hi - lo + 1;
        // (band, char) of the names in order.
        let mut text: Vec<(usize, char)> = Vec::new();
        for (k, p) in group.iter().enumerate() {
            if k > 0 {
                text.push((usize::MAX, SEPARATOR));
            }
            text.extend(plan.bands[p.band].name.chars().map(|c| (p.band, c)));
        }
        if room < 2 && text.len() > room {
            continue;
        }
        if text.len() > room {
            text.truncate(room - 1);
            let last_band = text.last().map_or(group[0].band, |t| t.0);
            text.push((last_band, '…'));
        }
        let x0 = lo + (room - text.len()) / 2;
        for (k, (band, ch)) in text.into_iter().enumerate() {
            let x = x0 + k;
            // The separator sits on whatever fill is under it.
            let band = if band == usize::MAX {
                match row[x] {
                    Slot::Fill(b) | Slot::Start(b) | Slot::End(b) | Slot::Text(b, _) => b,
                    Slot::Empty => group[0].band,
                }
            } else {
                band
            };
            row[x] = Slot::Text(band, ch);
        }
    }
    row
}

/// The Bandplan module's fields, top to bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BandplanField {
    #[default]
    Show,
    Plan,
    Colors,
}

impl BandplanField {
    pub const ALL: [BandplanField; 3] = [Self::Show, Self::Plan, Self::Colors];

    /// The field's content row in the module.
    pub fn row(self) -> u16 {
        Self::ALL.iter().position(|f| *f == self).unwrap_or(0) as u16
    }
}

/// The Bandplan module: the loaded plans, the shown one, on/off and the
/// field under the cursor. (The bandplan colors are a theme choice and live
/// in the theme registry.)
#[derive(Debug, Clone, PartialEq)]
pub struct BandplanModule {
    pub plans: Vec<BandPlan>,
    pub selected: usize,
    pub on: bool,
    pub field: BandplanField,
}

impl Default for BandplanModule {
    fn default() -> Self {
        Self {
            plans: vec![BandPlan::embedded()],
            selected: 0,
            on: true,
            field: BandplanField::Show,
        }
    }
}

/// Content rows of the module: its fields and an information line.
pub const MODULE_ROWS: u16 = 4;

impl BandplanModule {
    /// Replace the plans, keeping the shown one by name.
    pub fn set_plans(&mut self, plans: Vec<BandPlan>) {
        let keep = self.current().map(|p| p.name.clone());
        if plans.is_empty() {
            return;
        }
        self.plans = plans;
        self.selected = 0;
        if let Some(n) = keep {
            self.select(&n);
        }
    }

    /// The shown plan.
    pub fn current(&self) -> Option<&BandPlan> {
        self.plans.get(self.selected)
    }

    /// The plan drawn on the spectrum, when on.
    pub fn shown(&self) -> Option<&BandPlan> {
        self.current().filter(|_| self.on)
    }

    /// Show the plan of this name; false if there is none.
    pub fn select(&mut self, name: &str) -> bool {
        match self.plans.iter().position(|p| p.name == name) {
            Some(i) => {
                self.selected = i;
                true
            }
            None => false,
        }
    }

    /// The next / previous plan (wraps).
    pub fn step_plan(&mut self, delta: i32) {
        let n = self.plans.len() as i32;
        if n > 0 {
            self.selected = (self.selected as i32 + delta).rem_euclid(n) as usize;
        }
    }

    pub fn up(&mut self) {
        let i = self.field.row() as usize;
        self.field = BandplanField::ALL[i.saturating_sub(1)];
    }

    pub fn down(&mut self) {
        let i = self.field.row() as usize;
        self.field = BandplanField::ALL[(i + 1).min(BandplanField::ALL.len() - 1)];
    }

    /// The information line: band count and country.
    pub fn info(&self) -> String {
        match self.current() {
            Some(p) if p.country_name.is_empty() => format!("{} bands", p.bands.len()),
            Some(p) => format!("{} bands, {}", p.bands.len(), p.country_name),
            None => "No bandplan".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn band(name: &str, start: f64, end: f64) -> Band {
        Band {
            name: name.into(),
            kind: "amateur".into(),
            start,
            end,
        }
    }

    fn plan(bands: Vec<Band>) -> BandPlan {
        BandPlan {
            name: "T".into(),
            country_name: String::new(),
            country_code: String::new(),
            author_name: String::new(),
            author_url: String::new(),
            bands,
        }
    }

    fn text(row: &[Slot]) -> String {
        row.iter()
            .map(|s| match s {
                Slot::Empty => ' ',
                Slot::Fill(_) => '=',
                Slot::Start(_) => '[',
                Slot::End(_) => ']',
                Slot::Text(_, c) => *c,
            })
            .collect()
    }

    #[test]
    fn the_embedded_plan_is_mixed() {
        let p = BandPlan::embedded();
        assert_eq!(p.name, "Mixed");
        assert!(p.bands.len() > 50);
        assert!(p.bands.iter().any(|b| b.kind == "broadcast"));
    }

    #[test]
    fn a_band_is_filled_edged_and_named_in_its_middle() {
        // 0..100 Hz on 101 columns: one column per Hz.
        let p = plan(vec![band("AB", 20.0, 40.0)]);
        let row = layout_row(&p, 50.0, 100.0, 101);
        let t = text(&row);
        assert_eq!(&t[20..=40], "[========AB=========]");
        assert_eq!(row[29], Slot::Text(0, 'A'));
        assert!(t[..20].trim().is_empty() && t[41..].trim().is_empty());
    }

    #[test]
    fn a_band_running_off_screen_has_no_edge_there() {
        let p = plan(vec![band("X", -50.0, 10.0)]);
        let t = text(&layout_row(&p, 50.0, 100.0, 101));
        assert!(t.starts_with("====X"), "{t}");
        assert_eq!(&t[10..11], "]");
    }

    #[test]
    fn overlapping_names_are_listed_in_a_row() {
        let p = plan(vec![band("Marine", 20.0, 60.0), band("Pirate", 10.0, 60.0)]);
        let t = text(&layout_row(&p, 50.0, 100.0, 101));
        assert!(t.contains("Pirate│Marine"), "{t}");
    }

    #[test]
    fn touching_bands_are_named_separately() {
        let p = plan(vec![band("One", 0.0, 50.0), band("Two", 50.0, 100.0)]);
        let t = text(&layout_row(&p, 50.0, 100.0, 101));
        assert!(
            t.contains("One") && t.contains("Two") && !t.contains('│'),
            "{t}"
        );
    }

    #[test]
    fn a_long_name_is_cut_and_a_tiny_band_is_left_unnamed() {
        let p = plan(vec![band("Shortwave", 10.0, 16.0), band("Q", 40.0, 40.5)]);
        let row = layout_row(&p, 50.0, 100.0, 101);
        let t: Vec<char> = text(&row).chars().collect();
        assert_eq!(t[10..=16].iter().collect::<String>(), "[Shor…]");
        assert_eq!(t[40], '[', "a sub-column band still shows");
    }

    #[test]
    fn module_steps_and_keeps_the_plan_by_name() {
        let mut m = BandplanModule::default();
        let mut other = plan(vec![]);
        other.name = "Other".into();
        m.set_plans(vec![other, BandPlan::embedded()]);
        assert_eq!(m.current().unwrap().name, "Mixed", "kept by name");
        m.step_plan(1);
        assert_eq!(m.current().unwrap().name, "Other");
        m.on = false;
        assert!(m.shown().is_none());
        m.down();
        m.down();
        m.down();
        assert_eq!(m.field, BandplanField::Colors);
    }
}
