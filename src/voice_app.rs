//! The Voice view's notches in the app (0.4.14): adding, selecting,
//! moving, widening and removing them, and the On/Off switch. A notch sits
//! on the channel (an offset from the dial frequency), before the
//! demodulator; it is placed and seen in the channel spectrum and
//! waterfall. The notches are kept in the VFO's Voice settings (so they
//! survive a restart); the engine takes a change live. The view is drawn
//! by `ui::vfo_view`.

use crate::app::AppState;
use crate::ui::run::Action;
use crate::vfo::model::Mode;
use crate::vfo::types::voice::{
    MAX_NOTCHES, NOTCH_DEFAULT_WIDTH_HZ, NOTCH_MAX_WIDTH_HZ, NOTCH_MIN_WIDTH_HZ, Notch, Notches,
};

/// Moving a notch: Shift+Left/Right, PgUp/PgDn (Hz).
pub const MOVE_STEP_HZ: f64 = 10.0;
pub const MOVE_PAGE_HZ: f64 = 100.0;
/// AM: no notch is put on the carrier by `n` (within this many Hz).
const CARRIER_GUARD_HZ: f64 = 100.0;

/// The Voice view's own state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VoiceUi {
    /// The selected notch (index in frequency order).
    pub selected: usize,
}

/// The next width a step of `dir` gives (about 10%, at least 10 Hz).
fn step_width(w: f64, dir: i32) -> f64 {
    let step = ((w * 0.1 / 10.0).round() * 10.0).max(10.0);
    (w + f64::from(dir) * step).clamp(NOTCH_MIN_WIDTH_HZ, NOTCH_MAX_WIDTH_HZ)
}

impl AppState {
    /// Whether the Voice view is on screen (it then takes keys when the
    /// Work Area is focused).
    pub fn voice_view_shown(&self) -> bool {
        self.radio.active().is_voice() && self.vfo_view_visible
    }

    /// The active VFO's notches.
    pub fn notches(&self) -> Notches {
        Notches::from_settings(&self.radio.active().type_settings())
    }

    /// The selected notch's index, if there are notches.
    pub fn notch_selected(&self) -> Option<usize> {
        let n = self.notches().list.len();
        (n > 0).then(|| self.voice_ui.selected.min(n - 1))
    }

    /// The channel's centre relative to the dial (USB +bw/2, LSB -bw/2).
    fn channel_center_offset(&self) -> f64 {
        let v = self.radio.active();
        match v.mode {
            Mode::Usb => v.bandwidth_hz / 2.0,
            Mode::Lsb => -v.bandwidth_hz / 2.0,
            _ => 0.0,
        }
    }

    /// A notch offset on the 5 Hz grid within the channel view.
    fn clamp_offset(&self, off: f64) -> f64 {
        let c = self.channel_center_offset();
        let half = crate::ui::vfo_view::zoom_half_span(self.radio.active().bandwidth_hz, 0.0);
        ((off.clamp(c - half, c + half)) / 5.0).round() * 5.0
    }

    /// Store `n`, selecting the notch equal to `select` (after sorting).
    fn set_notches(&mut self, mut n: Notches, select: Option<Notch>) {
        n.list.sort_by(|a, b| a.offset_hz.total_cmp(&b.offset_hz));
        if let Some(sel) = select
            && let Some(i) = n.list.iter().position(|x| *x == sel)
        {
            self.voice_ui.selected = i;
        }
        let mut s = self.radio.active().type_settings();
        n.write(&mut s);
        self.radio.set_active_type_settings(&s);
        self.voice_ui.selected = self
            .voice_ui
            .selected
            .min(self.notches().list.len().saturating_sub(1));
    }

    /// Change the selected notch with `f`.
    fn edit_notch(&mut self, f: impl FnOnce(&mut Notch)) {
        let Some(i) = self.notch_selected() else {
            return;
        };
        let mut n = self.notches();
        f(&mut n.list[i]);
        let sel = n.list[i];
        self.set_notches(n, Some(sel));
    }

    /// Add a notch at `offset_hz` from the dial (the default width) and
    /// select it; switches the notches on. Ignored when the list is full.
    pub fn notch_add(&mut self, offset_hz: f64) {
        let mut n = self.notches();
        if n.list.len() >= MAX_NOTCHES {
            return;
        }
        let notch = Notch {
            offset_hz: self.clamp_offset(offset_hz),
            width_hz: NOTCH_DEFAULT_WIDTH_HZ,
        };
        n.list.push(notch);
        n.on = true;
        self.set_notches(n, Some(notch));
    }

    /// Add a notch on the strongest signal inside the passband of the
    /// newest channel spectrum, outside the existing notches (and off an
    /// AM carrier); the middle of the passband's upper half when nothing is
    /// known.
    pub fn notch_add_at_peak(&mut self) {
        let n = self.notches();
        let v = self.radio.active();
        let (bw, am) = (v.bandwidth_hz, v.mode == Mode::Am);
        let c = self.channel_center_offset();
        let row = &self.zoom_db;
        let bins = row.len();
        let span = self.zoom_span_hz;
        let off = (bins >= 2 && span > 0.0)
            .then(|| {
                let per = span / (bins - 1) as f64;
                let mid = (bins - 1) as f64 / 2.0;
                row.iter()
                    .enumerate()
                    .map(|(i, &db)| (c + (i as f64 - mid) * per, db))
                    .filter(|&(off, _)| (off - c).abs() <= bw / 2.0)
                    .filter(|&(off, _)| !am || off.abs() > CARRIER_GUARD_HZ)
                    .filter(|&(off, _)| {
                        !n.list
                            .iter()
                            .any(|x| (off - x.offset_hz).abs() <= x.width_hz / 2.0 + per)
                    })
                    .max_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(off, _)| off)
            })
            .flatten()
            .unwrap_or(c + bw / 4.0);
        self.notch_add(off);
    }

    /// The notch whose band holds `offset_hz` (the nearest centre among
    /// them).
    fn notch_at(&self, offset_hz: f64, slack_hz: f64) -> Option<usize> {
        self.notches()
            .list
            .iter()
            .enumerate()
            .filter(|(_, x)| (offset_hz - x.offset_hz).abs() <= x.width_hz / 2.0 + slack_hz)
            .min_by(|a, b| {
                (offset_hz - a.1.offset_hz)
                    .abs()
                    .total_cmp(&(offset_hz - b.1.offset_hz).abs())
            })
            .map(|(i, _)| i)
    }

    /// A click in the channel spectrum or waterfall at `offset_hz` from the
    /// dial (`slack_hz`: half a column): select the notch there, else add
    /// one there.
    pub fn notch_click(&mut self, offset_hz: f64, slack_hz: f64) {
        match self.notch_at(offset_hz, slack_hz) {
            Some(i) => self.voice_ui.selected = i,
            None => self.notch_add(offset_hz),
        }
    }

    /// Remove the selected notch (the next one is selected).
    pub fn notch_remove(&mut self) {
        let Some(i) = self.notch_selected() else {
            return;
        };
        let mut n = self.notches();
        n.list.remove(i);
        self.set_notches(n, None);
    }

    /// Select the previous (-1) or next (+1) notch by frequency, wrapping.
    pub fn notch_select(&mut self, dir: i32) {
        let len = self.notches().list.len();
        if len == 0 {
            return;
        }
        let i = self.notch_selected().unwrap_or(0) as i64 + i64::from(dir);
        self.voice_ui.selected = i.rem_euclid(len as i64) as usize;
    }

    /// Move the selected notch by `hz`.
    pub fn notch_move(&mut self, hz: f64) {
        let Some(i) = self.notch_selected() else {
            return;
        };
        let to = self.clamp_offset(self.notches().list[i].offset_hz + hz);
        self.edit_notch(|x| x.offset_hz = to);
    }

    /// Widen (+1) or narrow (-1) the selected notch.
    pub fn notch_widen(&mut self, dir: i32) {
        self.edit_notch(|x| x.width_hz = step_width(x.width_hz, dir));
    }

    /// The On/Off switch.
    pub fn notch_toggle(&mut self) {
        let mut n = self.notches();
        n.on = !n.on;
        self.set_notches(n, None);
    }

    /// A key while the Voice view has the focus; true when taken.
    pub fn voice_key(&mut self, action: Action) -> bool {
        // WFM with RDS (0.6.7-b): the RDS window's keys first
        if self.rds_shown() && self.rds_key(action) {
            return true;
        }
        match action {
            Action::Left => self.notch_select(-1),
            Action::Right => self.notch_select(1),
            Action::ShiftLeft => self.notch_move(-MOVE_STEP_HZ),
            Action::ShiftRight => self.notch_move(MOVE_STEP_HZ),
            Action::PageDown => self.notch_move(-MOVE_PAGE_HZ),
            Action::PageUp => self.notch_move(MOVE_PAGE_HZ),
            Action::AltLeft | Action::Down => self.notch_widen(-1),
            Action::AltRight | Action::Up => self.notch_widen(1),
            Action::Char('n') => self.notch_add_at_peak(),
            Action::Delete | Action::Backspace => self.notch_remove(),
            Action::Enter => self.notch_toggle(),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn voice_state() -> AppState {
        let mut s = AppState::default();
        s.radio.set_mode(Mode::Usb);
        s.vfo_view_visible = true;
        s
    }

    fn hz(s: &AppState) -> Vec<f64> {
        s.notches().list.iter().map(|n| n.offset_hz).collect()
    }

    #[test]
    fn adding_switches_on_and_selects_and_the_list_stays_in_order() {
        let mut s = voice_state();
        assert!(!s.notches().on);
        s.notch_add(1_500.0);
        s.notch_add(700.0);
        assert!(s.notches().on);
        assert_eq!(hz(&s), [700.0, 1_500.0]);
        assert_eq!(s.notch_selected(), Some(0), "the new one");
        // moved past its neighbour, it stays selected
        for _ in 0..9 {
            s.voice_key(Action::PageUp);
        }
        assert_eq!(hz(&s), [1_500.0, 1_600.0]);
        assert_eq!(s.notch_selected(), Some(1));
    }

    #[test]
    fn keys_select_move_widen_toggle_and_remove() {
        let mut s = voice_state();
        s.notch_add(500.0);
        s.notch_add(2_000.0);
        assert!(s.voice_key(Action::Left));
        assert_eq!(s.notch_selected(), Some(0));
        s.voice_key(Action::Left);
        assert_eq!(s.notch_selected(), Some(1), "wraps");
        s.voice_key(Action::ShiftLeft);
        assert_eq!(hz(&s), [500.0, 1_990.0]);
        s.voice_key(Action::AltRight);
        s.voice_key(Action::Up);
        assert_eq!(s.notches().list[1].width_hz, 120.0);
        s.voice_key(Action::Down);
        assert_eq!(s.notches().list[1].width_hz, 110.0);
        s.voice_key(Action::Enter);
        assert!(!s.notches().on);
        s.voice_key(Action::Delete);
        assert_eq!(hz(&s), [500.0]);
        assert_eq!(s.notch_selected(), Some(0));
        assert!(!s.voice_key(Action::Char('x')));
    }

    #[test]
    fn a_click_selects_the_notch_under_it_or_adds_one() {
        let mut s = voice_state();
        s.notch_add(1_000.0);
        s.notch_add(3_000.0);
        s.notch_click(1_030.0, 10.0);
        assert_eq!(s.notch_selected(), Some(0));
        s.notch_click(2_000.0, 10.0);
        assert_eq!(hz(&s), [1_000.0, 2_000.0, 3_000.0]);
        assert_eq!(s.notch_selected(), Some(1));
    }

    #[test]
    fn notches_are_limited_and_clamped_to_the_view() {
        let mut s = voice_state();
        // USB 2.8 kHz: the view is the channel centre (dial + 1.4 kHz)
        // +/-4.2 kHz
        s.notch_add(9_000.0);
        assert_eq!(hz(&s), [5_600.0]);
        s.notch_move(-10_000.0);
        assert_eq!(hz(&s), [-2_800.0]);
        for i in 0..10 {
            s.notch_add(100.0 * f64::from(i + 2));
        }
        assert_eq!(s.notches().list.len(), MAX_NOTCHES);
        for _ in 0..100 {
            s.notch_widen(1);
        }
        assert_eq!(
            s.notches().list[s.notch_selected().unwrap()].width_hz,
            NOTCH_MAX_WIDTH_HZ
        );
    }

    #[test]
    fn the_notches_survive_the_profile_and_a_mode_change_but_not_a_bookmark() {
        let mut s = voice_state();
        s.notch_add(1_234.0);
        let e = s.radio.active().to_entry();
        let v = crate::vfo::model::Vfo::from_entry("Master", &e);
        let n = Notches::from_settings(&v.type_settings());
        assert!(n.on);
        assert_eq!(n.list[0].offset_hz, 1_235.0, "5 Hz grid");
        // a mode change keeps them
        let i = s
            .radio
            .setting_fields()
            .iter()
            .position(|f| f.key == "mode")
            .unwrap();
        s.radio.step_setting(i, 1);
        assert_eq!(s.notches().list.len(), 1);
        // a bookmark from this VFO does not carry them
        let b = crate::bookmarks::model::Bookmark::from_vfo("b", s.radio.active());
        assert!(!b.settings.contains_key("notches"));
    }

    #[test]
    fn n_notches_the_strongest_signal_in_the_passband_but_not_an_am_carrier() {
        let mut s = voice_state();
        s.radio.set_mode(Mode::Am); // 10 kHz: the view is +/-15 kHz
        s.zoom_span_hz = 30_000.0;
        // 301 bins of 100 Hz from -15 kHz: the carrier at 0, a whistle at
        // -2 kHz, a stronger signal outside the passband at +8 kHz
        let mut row = vec![-100.0f32; 301];
        row[150] = 0.0;
        row[130] = -20.0;
        row[230] = -5.0;
        s.zoom_db = row;
        s.voice_key(Action::Char('n'));
        assert_eq!(hz(&s), [-2_000.0]);
        s.voice_key(Action::Char('n'));
        assert_eq!(hz(&s).len(), 2, "the next strongest, not the same");
        assert!(!hz(&s).contains(&0.0), "never the carrier");
    }
}
