//! Arranging the left-panel modules (spec 55): `A` or `[Arrange]` folds
//! every module to its title line; Tab / Shift+Tab pick one, Up / Down move
//! it, ENTER keeps the order, Esc goes back to the old one, `R` the
//! built-in one. Alt+Up / Alt+Down move the focused module without the mode.

use crate::app::AppState;
use crate::ui::nav::{DEFAULT_ORDER, Focus, MODULES, move_module};
use crate::ui::run::Action;

/// What arranging goes back to on Esc.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Arrange {
    pub order: [Focus; MODULES],
    pub focus: Focus,
}

/// The hint the status bar shows while arranging.
pub const HINT: &str =
    "Arranging modules:  Up/Down move  ·  Tab next  ·  Enter keep  ·  Esc cancel  ·  R default";

impl AppState {
    /// `A`, `[Arrange]`: start arranging, on the focused module (else the
    /// top one).
    pub fn start_arrange(&mut self) {
        if self.arrange.is_some() {
            return;
        }
        self.arrange = Some(Arrange {
            order: self.nav.order,
            focus: self.nav.focus,
        });
        self.global_editing = false;
        if !self.nav.focus.is_module() {
            self.nav.focus = self.nav.order[0];
        }
    }

    /// ENTER: keep the order (saved with the config).
    pub fn arrange_keep(&mut self) {
        if let Some(a) = self.arrange.take()
            && !a.focus.is_module()
        {
            self.nav.focus = a.focus;
        }
    }

    /// Esc: the order and the focus as they were.
    pub fn arrange_cancel(&mut self) {
        if let Some(a) = self.arrange.take() {
            self.nav.order = a.order;
            self.nav.focus = a.focus;
        }
    }

    /// Move `f` one place up (`dir` < 0) or down.
    pub fn move_panel_module(&mut self, f: Focus, dir: i32) {
        move_module(&mut self.nav.order, f, dir);
    }

    /// Alt+Up / Alt+Down: move the focused module, if a module is focused.
    pub fn move_focused_module(&mut self, dir: i32) {
        if self.nav.focus.is_module() {
            self.move_panel_module(self.nav.focus, dir);
        }
    }

    /// Ctrl+`n`: focus the `n`th place from the top, folded or not (spec
    /// 68): a module, or a VFO's block (that VFO becomes active).
    pub fn jump_to_module(&mut self, n: u8) {
        use crate::ui::panel::{Slot, panel_slots};
        let slots = panel_slots(self);
        match (n as usize).checked_sub(1).and_then(|i| slots.get(i)) {
            Some(Slot::Module(f)) => self.nav.focus = *f,
            Some(Slot::Vfo(i)) => self.focus_vfo(*i),
            None => {}
        }
    }

    /// A key while arranging: the mode takes every key (`q` keeps the
    /// order and quits).
    pub fn arrange_key(&mut self, action: Action) {
        use crate::ui::nav::NavKey;
        let o = self.nav.order;
        let at = o.iter().position(|f| *f == self.nav.focus).unwrap_or(0);
        match action {
            Action::Up | Action::AltUp => self.move_focused_module(-1),
            Action::Down | Action::AltDown => self.move_focused_module(1),
            Action::Nav(NavKey::Tab) => self.nav.focus = o[(at + 1) % MODULES],
            Action::Nav(NavKey::BackTab) => self.nav.focus = o[(at + MODULES - 1) % MODULES],
            Action::JumpModule(n) => self.jump_to_module(n),
            Action::Home => self.nav.focus = o[0],
            Action::End => self.nav.focus = o[MODULES - 1],
            Action::Enter | Action::Arrange => self.arrange_keep(),
            Action::Escape => self.arrange_cancel(),
            Action::Char('r' | 'R') => self.nav.order = DEFAULT_ORDER,
            // the order kept, then the quit (its dialog takes the keys)
            Action::Quit => {
                self.arrange_keep();
                self.request_quit();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::app::AppState;
    use crate::ui::nav::{DEFAULT_ORDER, Focus};
    use crate::ui::run::{Action, apply_action};

    fn order(s: &AppState) -> Vec<&'static str> {
        s.nav.order.iter().map(|f| f.name()).collect()
    }

    #[test]
    fn arranging_moves_picks_keeps_and_cancels() {
        let mut s = AppState::with_mock_source();
        s.nav.focus = Focus::Global;
        apply_action(&mut s, Action::Arrange);
        assert!(s.arrange.is_some());
        assert_eq!(s.nav.focus, Focus::Source, "the top module");
        // every module is one line
        assert!(crate::ui::panel::module_heights(&s).iter().all(|h| *h == 1));
        apply_action(&mut s, Action::Down);
        apply_action(&mut s, Action::Down);
        assert_eq!(
            order(&s),
            [
                "Radio",
                "Bookmarks",
                "Source",
                "Stations",
                "Schedule",
                "Report",
                "Bandplan"
            ]
        );
        // Tab picks the next module in the new order; the old focus keys
        // do nothing to the modules
        apply_action(&mut s, Action::Nav(crate::ui::nav::NavKey::Tab));
        assert_eq!(s.nav.focus, Focus::Stations);
        apply_action(&mut s, Action::Up);
        apply_action(&mut s, Action::Up);
        apply_action(&mut s, Action::Up);
        apply_action(&mut s, Action::Up);
        apply_action(&mut s, Action::Up);
        assert_eq!(order(&s)[0], "Stations", "stops at the top");
        apply_action(&mut s, Action::Escape);
        assert!(s.arrange.is_none());
        assert_eq!(s.nav.order, DEFAULT_ORDER, "Esc: as it was");
        assert_eq!(s.nav.focus, Focus::Global);
        // again, kept with ENTER, and in the config
        apply_action(&mut s, Action::Arrange);
        apply_action(&mut s, Action::Down);
        apply_action(&mut s, Action::Enter);
        assert!(s.arrange.is_none());
        assert_eq!(s.nav.focus, Focus::Global, "back where it was");
        let cfg = s.to_config();
        assert_eq!(cfg.panel_order[..2], ["Radio", "Source"]);
        let mut t = AppState::with_mock_source();
        t.apply_config(&cfg);
        assert_eq!(t.nav.order, s.nav.order);
        // R: the built-in order (and nothing in the config)
        apply_action(&mut s, Action::Arrange);
        apply_action(&mut s, Action::Char('R'));
        apply_action(&mut s, Action::Enter);
        assert_eq!(s.nav.order, DEFAULT_ORDER);
        assert!(s.to_config().panel_order.is_empty());
    }

    #[test]
    fn alt_arrows_move_the_focused_module() {
        let mut s = AppState::with_mock_source();
        s.nav.focus = Focus::Bandplan;
        apply_action(&mut s, Action::AltUp);
        assert_eq!(s.nav.order[5], Focus::Bandplan);
        assert!(s.arrange.is_none());
        s.nav.focus = Focus::Global;
        apply_action(&mut s, Action::AltDown);
        assert_eq!(s.nav.order[5], Focus::Bandplan, "nothing without a module");
    }
}
