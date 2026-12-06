//! Focus / navigation state machine (pure).
//!
//! Step 1 seam: TAB / Shift+TAB cycle focus across the focusable regions, and
//! `+` / `-` collapse or expand the focused left-panel module. This module is
//! deliberately free of any terminal I/O so it can be unit-tested directly;
//! crossterm key events are translated into `NavKey` at the UI edge.

/// The focusable regions of the screen, in TAB order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// Top global-controls bar (Start/Stop, volume, toggles, frequency).
    Global,
    /// Source module (left panel).
    Source,
    /// Radio / VFOs module (left panel).
    Radio,
    /// Bookmarks module (left panel).
    Bookmarks,
    /// Schedule module (left panel).
    Schedule,
    /// Report module (left panel, 0.3.0).
    Report,
    /// Bandplan module (left panel, 0.4.9).
    Bandplan,
    /// Stations module: the EiBi schedule (left panel, spec 54).
    Stations,
    /// The active VFO's Work Area view, when it takes keys (DSC, spec 14.6)
    /// and is on screen.
    WorkArea,
}

/// The left-panel modules.
pub const MODULES: usize = 7;

/// The left-panel modules from the top, as built in: Stations after
/// Bookmarks, as they belong together (spec 54.10). The user may arrange
/// them (`NavState::order`, spec 55).
pub const DEFAULT_ORDER: [Focus; MODULES] = [
    Focus::Source,
    Focus::Radio,
    Focus::Bookmarks,
    Focus::Stations,
    Focus::Schedule,
    Focus::Report,
    Focus::Bandplan,
];

impl Focus {
    /// The TAB cycle: Global, the modules in panel order, the Work Area.
    fn cycle(order: &[Focus; MODULES]) -> [Focus; MODULES + 2] {
        let mut c = [Focus::Global; MODULES + 2];
        c[1..=MODULES].copy_from_slice(order);
        c[MODULES + 1] = Focus::WorkArea;
        c
    }

    /// Next region in TAB order, wrapping around.
    fn next(self, order: &[Focus; MODULES]) -> Focus {
        let c = Self::cycle(order);
        let i = c.iter().position(|f| *f == self).unwrap_or(0);
        c[(i + 1) % c.len()]
    }

    /// Previous region in TAB order, wrapping around.
    fn prev(self, order: &[Focus; MODULES]) -> Focus {
        let c = Self::cycle(order);
        let n = c.len();
        let i = c.iter().position(|f| *f == self).unwrap_or(0);
        c[(i + n - 1) % n]
    }

    /// A module's name in the config (`panel_order`).
    pub fn name(self) -> &'static str {
        match self {
            Focus::Global => "Global",
            Focus::Source => "Source",
            Focus::Radio => "Radio",
            Focus::Bookmarks => "Bookmarks",
            Focus::Schedule => "Schedule",
            Focus::Report => "Report",
            Focus::Bandplan => "Bandplan",
            Focus::Stations => "Stations",
            Focus::WorkArea => "WorkArea",
        }
    }

    /// Whether this region is a left-panel module.
    pub fn is_module(self) -> bool {
        DEFAULT_ORDER.contains(&self)
    }

    /// Whether this region is a collapsible left-panel module.
    fn is_collapsible(self) -> bool {
        matches!(
            self,
            Focus::Source
                | Focus::Radio
                | Focus::Bookmarks
                | Focus::Schedule
                | Focus::Report
                | Focus::Bandplan
                | Focus::Stations
        )
    }
}

/// Abstract navigation inputs, decoupled from crossterm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavKey {
    /// TAB: focus next region.
    Tab,
    /// Shift+TAB: focus previous region.
    BackTab,
    /// `+`: expand the focused module.
    Expand,
    /// `-`: collapse the focused module.
    Collapse,
}

/// Collapsed/expanded state of the left-panel modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Collapsed {
    pub source: bool,
    pub bookmarks: bool,
    pub schedule: bool,
    pub report: bool,
    pub bandplan: bool,
    pub stations: bool,
}

impl Collapsed {
    fn set(&mut self, focus: Focus, value: bool) {
        match focus {
            Focus::Source => self.source = value,
            Focus::Bookmarks => self.bookmarks = value,
            Focus::Schedule => self.schedule = value,
            Focus::Report => self.report = value,
            Focus::Bandplan => self.bandplan = value,
            Focus::Stations => self.stations = value,
            // each VFO block folds on its own (`Vfo::collapsed`)
            Focus::Radio | Focus::Global | Focus::WorkArea => {}
        }
    }
}

/// Navigation state: which region is focused and the modules' collapse flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NavState {
    pub focus: Focus,
    pub collapsed: Collapsed,
    /// Whether the Work Area takes part in the TAB cycle (its view is on
    /// screen and takes keys).
    pub work_area: bool,
    /// The left-panel modules from the top (spec 55); TAB follows it.
    pub order: [Focus; MODULES],
}

impl Default for NavState {
    fn default() -> Self {
        Self {
            focus: Focus::Global,
            collapsed: Collapsed::default(),
            work_area: false,
            order: DEFAULT_ORDER,
        }
    }
}

impl NavState {
    /// Enable or disable the Work Area stop; a focused Work Area that goes
    /// away hands the focus to Global.
    pub fn set_work_area(&mut self, on: bool) {
        self.work_area = on;
        if !on && self.focus == Focus::WorkArea {
            self.focus = Focus::Global;
        }
    }
}

/// The order kept in the config: the known modules in the order given
/// (unknown names and repeats dropped); one not listed (say, added in a
/// later version) goes after the module it follows in the default order.
pub fn order_from_names(names: &[String]) -> [Focus; MODULES] {
    let mut v: Vec<Focus> = Vec::with_capacity(MODULES);
    for n in names {
        if let Some(f) = DEFAULT_ORDER.iter().find(|f| f.name() == n.trim())
            && !v.contains(f)
        {
            v.push(*f);
        }
    }
    for (k, f) in DEFAULT_ORDER.iter().enumerate() {
        if v.contains(f) {
            continue;
        }
        let at = DEFAULT_ORDER[..k]
            .iter()
            .rev()
            .find_map(|p| v.iter().position(|x| x == p))
            .map_or(0, |p| p + 1);
        v.insert(at, *f);
    }
    let mut out = DEFAULT_ORDER;
    out.copy_from_slice(&v);
    out
}

/// The order's names for the config.
pub fn order_names(order: &[Focus; MODULES]) -> Vec<String> {
    order.iter().map(|f| f.name().to_string()).collect()
}

/// Move module `f` one place up (`dir` < 0) or down; false at an end.
pub fn move_module(order: &mut [Focus; MODULES], f: Focus, dir: i32) -> bool {
    let Some(i) = order.iter().position(|x| *x == f) else {
        return false;
    };
    let j = i as i32 + dir.signum();
    if j < 0 || j >= MODULES as i32 || dir == 0 {
        return false;
    }
    order.swap(i, j as usize);
    true
}

/// Apply a navigation key, returning the new state. Pure function.
pub fn handle_nav(state: NavState, key: NavKey) -> NavState {
    let mut s = state;
    match key {
        NavKey::Tab => {
            s.focus = s.focus.next(&s.order);
            if s.focus == Focus::WorkArea && !s.work_area {
                s.focus = s.focus.next(&s.order);
            }
        }
        NavKey::BackTab => {
            s.focus = s.focus.prev(&s.order);
            if s.focus == Focus::WorkArea && !s.work_area {
                s.focus = s.focus.prev(&s.order);
            }
        }
        NavKey::Expand => {
            if s.focus.is_collapsible() {
                s.collapsed.set(s.focus, false);
            }
        }
        NavKey::Collapse => {
            if s.focus.is_collapsible() {
                s.collapsed.set(s.focus, true);
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_cycles_forward_and_wraps() {
        let s = NavState::default();
        assert_eq!(s.focus, Focus::Global);
        let s = handle_nav(s, NavKey::Tab);
        assert_eq!(s.focus, Focus::Source);
        let s = handle_nav(s, NavKey::Tab);
        assert_eq!(s.focus, Focus::Radio);
        let s = handle_nav(s, NavKey::Tab);
        assert_eq!(s.focus, Focus::Bookmarks);
        let s = handle_nav(s, NavKey::Tab);
        assert_eq!(s.focus, Focus::Stations);
        let s = handle_nav(s, NavKey::Tab);
        assert_eq!(s.focus, Focus::Schedule);
        let s = handle_nav(s, NavKey::Tab);
        assert_eq!(s.focus, Focus::Report);
        let s = handle_nav(s, NavKey::Tab);
        assert_eq!(s.focus, Focus::Bandplan);
        let s = handle_nav(s, NavKey::Tab);
        assert_eq!(s.focus, Focus::Global, "TAB wraps back to Global");
    }

    #[test]
    fn back_tab_cycles_backward_and_wraps() {
        let s = NavState::default();
        let s = handle_nav(s, NavKey::BackTab);
        assert_eq!(
            s.focus,
            Focus::Bandplan,
            "Shift+TAB from Global wraps to Bandplan"
        );
        let s = handle_nav(s, NavKey::BackTab);
        assert_eq!(s.focus, Focus::Report);
    }

    #[test]
    fn the_work_area_joins_the_cycle_only_when_enabled() {
        let mut s = NavState {
            focus: Focus::Bandplan,
            ..NavState::default()
        };
        s.set_work_area(true);
        let s2 = handle_nav(s, NavKey::Tab);
        assert_eq!(s2.focus, Focus::WorkArea);
        assert_eq!(handle_nav(s2, NavKey::Tab).focus, Focus::Global);
        let back = handle_nav(
            NavState {
                focus: Focus::Global,
                ..s
            },
            NavKey::BackTab,
        );
        assert_eq!(back.focus, Focus::WorkArea);
        let mut s3 = s2;
        s3.set_work_area(false);
        assert_eq!(s3.focus, Focus::Global, "focus leaves a hidden view");
    }

    #[test]
    fn collapse_and_expand_focused_module() {
        let s = NavState {
            focus: Focus::Bookmarks,
            ..NavState::default()
        };
        let s = handle_nav(s, NavKey::Collapse);
        assert!(s.collapsed.bookmarks, "focused Bookmarks collapses");
        assert!(!s.collapsed.source, "other modules unaffected");
        let s = handle_nav(s, NavKey::Expand);
        assert!(!s.collapsed.bookmarks, "focused Bookmarks expands again");
    }

    #[test]
    fn tab_follows_the_users_order() {
        let mut s = NavState::default();
        assert!(move_module(&mut s.order, Focus::Bandplan, -1));
        assert_eq!(s.order[5], Focus::Bandplan);
        s.focus = Focus::Schedule;
        assert_eq!(handle_nav(s, NavKey::Tab).focus, Focus::Bandplan);
        assert_eq!(handle_nav(s, NavKey::BackTab).focus, Focus::Stations);
        let mut o = DEFAULT_ORDER;
        assert!(
            !move_module(&mut o, Focus::Source, -1),
            "already at the top"
        );
        assert!(
            !move_module(&mut o, Focus::Bandplan, 1),
            "already at the bottom"
        );
        assert_eq!(o, DEFAULT_ORDER);
    }

    #[test]
    fn the_saved_order_is_read_forgivingly() {
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut o = DEFAULT_ORDER;
        o.reverse();
        assert_eq!(order_from_names(&order_names(&o)), o, "round trip");
        assert_eq!(order_from_names(&[]), DEFAULT_ORDER);
        // unknown and repeated names dropped; the missing ones after the
        // module before them in the default order
        let got = order_from_names(&names(&[
            "Bandplan", "Nonsense", "Radio", "Bandplan", "Report",
        ]));
        assert_eq!(
            got,
            [
                Focus::Source,
                Focus::Bandplan,
                Focus::Radio,
                Focus::Bookmarks,
                Focus::Stations,
                Focus::Schedule,
                Focus::Report,
            ]
        );
    }

    #[test]
    fn collapse_on_global_is_noop() {
        let s = NavState::default();
        assert_eq!(s.focus, Focus::Global);
        let after = handle_nav(s, NavKey::Collapse);
        assert_eq!(after, s, "Global is not collapsible; state unchanged");
    }
}
