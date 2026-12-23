//! Radio module state: the VFO list, the active VFO, and the frequency entry
//! bound to it (pure).
//!
//! Piece A of step 3. The Master VFO is always present at index 0. One VFO is
//! "active"; frequency edits and mode/bandwidth changes target it. Adding and
//! removing secondary VFOs arrives in step 4, so this step keeps a single
//! Master but the collection shape is already in place.
//
// NOTE(step3->4/5): some accessors (active_index, set_active, set_mode) are
// used by tests now and by multi-VFO selection (step 4) / bookmark apply
// (step 5). The allow is narrowed as those steps consume them.
#![allow(dead_code)]

use crate::freq::{CommitResult, FreqEntry};
use crate::vfo::model::{Mode, Vfo};

/// The editable fields in the Radio module, in navigation order. The type's
/// own rows are `Setting(i)`: the i-th visible field of its schema (spec
/// 13.3), so they change with the type and its settings (Voice: CW tone only
/// in CW, AM AGC only in AM).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RadioField {
    Frequency,
    /// The VFO's type (`Voice`, ...).
    Type,
    /// The tuning step of the type (Voice: of its mode): the wheel over the
    /// spectrum tunes by it.
    Step,
    /// The i-th visible field of the active type's schema.
    Setting(u8),
    Audio,
    /// The VFO's `[ ] Mute` checkbox (its audio output only).
    Mute,
    /// `[x] Native`: record the type's native output.
    RecNative,
    /// `[ ] Baseband`: record the IQ.
    RecBaseband,
    /// `[ ] Minimize baseband`.
    RecMinimize,
    /// Recording file-name template.
    RecName,
    /// Recording folder (global, shown with the VFO's recorder).
    RecDir,
    /// The [Record] / [Stop] button.
    Record,
    /// The `[x] On [Rename] [Remove]` row, shown when there are several
    /// VFOs (Master has only `[x] On`; 1.0.0, spec 37.3); the button under
    /// the cursor is `RadioModule::manage_button`.
    Manage,
    /// The VFO's own volume stepper (1.0.0).
    Volume,
    /// `[Add VFO]`, the last VFO block's last row (1.0.0).
    AddVfo,
    /// ALE's `Networks: [HFGCS,HFLink,+2]`: the networks on with a channel
    /// in the span; ENTER opens the ALE view's Networks tab (0.5.14).
    Networks,
}

impl RadioField {
    /// Voice's rows by position (Mode, Bandwidth, then CW tone in CW / AM
    /// AGC in AM).
    pub const MODE: RadioField = RadioField::Setting(0);
    pub const BANDWIDTH: RadioField = RadioField::Setting(1);
    pub const CW_TONE: RadioField = RadioField::Setting(2);
    pub const AM_AGC: RadioField = RadioField::Setting(2);
}

/// Clamp a CW pitch to the allowed range (250..3000 Hz).
fn clamp_cw_tone(hz: f64) -> f64 {
    use crate::vfo::model::{CW_TONE_MAX_HZ, CW_TONE_MIN_HZ};
    hz.clamp(CW_TONE_MIN_HZ, CW_TONE_MAX_HZ)
}

/// The Radio module: one or more VFOs with an active selection and the
/// frequency editor for the active VFO.
#[derive(Debug, Clone, PartialEq)]
pub struct RadioModule {
    vfos: Vec<Vfo>,
    active: usize,
    freq: FreqEntry,
    /// Which field the in-module cursor is on.
    field: RadioField,
    /// Whether the selected field is being edited.
    editing: bool,
    /// Available audio output options (system default is implicit at index 0
    /// and not stored here).
    audio_options: Vec<crate::engine::audio::OutputOption>,
    /// The button of the `Manage` row under the cursor: 0 `[x] On`, 1
    /// `[Rename]`, 2 `[Remove]`.
    manage_button: usize,
}

impl RadioModule {
    /// Create with a Master VFO tuned to `master_hz`.
    pub fn new(master_hz: u64) -> Self {
        Self {
            vfos: vec![Vfo::master(master_hz)],
            active: 0,
            freq: FreqEntry::new(master_hz),
            field: RadioField::Frequency,
            editing: false,
            audio_options: Vec::new(),
            manage_button: 0,
        }
    }

    /// The fields visible for the active VFO, in navigation order. `CwTone`
    /// appears only in CW mode.
    pub fn visible_fields(&self) -> Vec<RadioField> {
        let mut f = Vec::new();
        if self.vfos.len() > 1 {
            f.push(RadioField::Manage);
        }
        f.extend([RadioField::Frequency, RadioField::Type]);
        let n = self.setting_fields().len().min(u8::MAX as usize);
        f.extend((0..n).map(|i| RadioField::Setting(i as u8)));
        if self.is_ale() {
            f.push(RadioField::Networks);
        }
        f.push(RadioField::Step);
        if self.has_audio() {
            f.extend([RadioField::Audio, RadioField::Volume, RadioField::Mute]);
        }
        f.extend([
            RadioField::RecNative,
            RadioField::RecBaseband,
            RadioField::RecMinimize,
            RadioField::RecName,
            RadioField::RecDir,
            RadioField::Record,
        ]);
        if self.active + 1 == self.vfos.len() {
            f.push(RadioField::AddVfo);
        }
        f
    }

    /// The `Manage` row's button under the cursor (0 `[x] On`, 1
    /// `[Rename]`, 2 `[Remove]`).
    pub fn manage_button(&self) -> usize {
        self.manage_button.min(self.manage_buttons() - 1)
    }

    /// How many buttons the `Manage` row has (Master: only `[x] On`).
    pub fn manage_buttons(&self) -> usize {
        self.manage_kinds().len()
    }

    /// What the `Manage` row's buttons do, in order: 0 `[x] On`, 1
    /// `[Rename]`, 2 `[Remove]`. Master has only the first; a job's own
    /// VFO has no `[Rename]` (spec 37.7).
    pub fn manage_kinds(&self) -> &'static [usize] {
        if self.active == 0 {
            &[0]
        } else if self.active().job.is_some() {
            &[0, 2]
        } else {
            &[0, 1, 2]
        }
    }

    /// What the button under the cursor does (see [`Self::manage_kinds`]).
    pub fn manage_kind(&self) -> usize {
        let k = self.manage_kinds();
        k[self.manage_button().min(k.len() - 1)]
    }

    /// Move the `Manage` row's button cursor by `dir`, wrapping.
    pub fn step_manage_button(&mut self, dir: i32) {
        let n = self.manage_buttons() as i32;
        self.manage_button = (self.manage_button() as i32 + dir).rem_euclid(n) as usize;
    }

    pub fn set_manage_button(&mut self, b: usize) {
        self.manage_button = b.min(self.manage_buttons() - 1);
    }

    /// Make VFO `idx` active as its block takes the focus: no edit carried
    /// over, the field cursor kept where the new VFO has that row. False
    /// for an index out of range.
    pub fn focus_vfo(&mut self, idx: usize) -> bool {
        if idx >= self.vfos.len() || idx == self.active {
            return idx < self.vfos.len();
        }
        self.editing = false;
        self.set_active(idx);
        self.manage_button = 0;
        self.clamp_field();
        true
    }

    /// Make `idx` the active index and nothing else (the editor, the field
    /// and the edit stay): `AppState::with_vfo` lends the active role for a
    /// moment and gives it back.
    pub fn swap_active_index(&mut self, idx: usize) {
        if idx < self.vfos.len() {
            self.active = idx;
        }
    }

    /// A copy whose active VFO is `idx`, for drawing that VFO's block (the
    /// rows are built from the active VFO).
    pub fn viewed_as(&self, idx: usize) -> RadioModule {
        let mut m = self.clone();
        m.editing = false;
        m.set_active(idx.min(self.vfos.len() - 1));
        m
    }

    /// Step the active VFO's volume by `dir` tenths.
    pub fn step_volume(&mut self, dir: i32) {
        let i = self.active;
        let v = self.vfos[i].volume + dir as f32 * 0.1;
        self.set_volume(i, v);
    }

    /// Flip one recording choice (Native / Baseband / Minimize) of the
    /// active VFO. Locked while recording.
    pub fn toggle_rec(&mut self, f: RadioField) {
        if f == RadioField::RecNative && self.native_always_on() {
            return;
        }
        let v = self.active_mut();
        if v.recording {
            return;
        }
        match f {
            RadioField::RecNative => v.rec.native = !v.rec.native,
            RadioField::RecBaseband => v.rec.baseband = !v.rec.baseband,
            RadioField::RecMinimize => v.rec.minimize = !v.rec.minimize,
            _ => {}
        }
    }

    /// Whether `f` is a folder setting (edited in a prompt).
    pub fn is_path(&self, f: RadioField) -> bool {
        let RadioField::Setting(i) = f else {
            return false;
        };
        self.setting_field(i as usize)
            .is_some_and(|f| matches!(f.kind, crate::vfo::types::FieldKind::Path))
    }

    /// Whether the active type always records its native output (DSC).
    pub fn native_always_on(&self) -> bool {
        self.active()
            .type_def()
            .is_some_and(|t| t.native_always_on())
    }

    /// Whether `f` is one of the recording checkboxes.
    pub fn is_rec_check(f: RadioField) -> bool {
        matches!(
            f,
            RadioField::RecNative | RadioField::RecBaseband | RadioField::RecMinimize
        )
    }

    /// Mute / unmute the active VFO's audio output.
    pub fn toggle_mute(&mut self) {
        let v = self.active_mut();
        v.muted = !v.muted;
    }

    /// Set the active VFO's mute (a scheduled job, and restoring after it).
    // NOTE(step 6): jobs run on Master; target it explicitly with more VFOs.
    pub fn set_muted(&mut self, muted: bool) {
        self.active_mut().muted = muted;
    }

    /// Switch the active VFO's recording on/off.
    pub fn toggle_recording(&mut self) {
        let v = self.active_mut();
        v.recording = !v.recording;
        if !v.recording {
            v.rec_dir = None;
        }
    }

    /// Start recording the outputs `native` / `baseband` (a scheduled job;
    /// Minimize stays the VFO's own). Returns the choice it replaced, so it
    /// can be restored when the job ends.
    pub fn start_recording_as(&mut self, native: bool, baseband: bool) -> crate::record::RecChoice {
        let v = self.active_mut();
        let prev = v.rec;
        v.rec.native = native;
        v.rec.baseband = baseband;
        v.recording = true;
        prev
    }

    /// Set the recording choice while not recording (restoring it after a
    /// job).
    pub fn set_rec_choice(&mut self, rec: crate::record::RecChoice) {
        let v = self.active_mut();
        if !v.recording {
            v.rec = rec;
        }
    }

    /// The recordings folder of the job recording on the active VFO (spec
    /// 57); empty: its type's.
    pub fn set_job_rec_dir(&mut self, dir: &str) {
        let d = dir.trim();
        self.active_mut().rec_dir = (!d.is_empty()).then(|| d.to_string());
    }

    /// Switch recording off (Stop, or a failed start).
    pub fn stop_recording(&mut self) {
        let v = self.active_mut();
        v.recording = false;
        v.rec_dir = None;
    }

    /// Set the active VFO's file-name template (blank = SDR++ default).
    pub fn set_rec_template(&mut self, t: &str) {
        let t = t.trim();
        self.active_mut().rec_template = if t.is_empty() {
            crate::record::naming::DEFAULT_TEMPLATE.to_string()
        } else {
            t.to_string()
        };
    }

    /// The field the cursor is on.
    pub fn field(&self) -> RadioField {
        self.field
    }

    /// Whether the selected field is being edited.
    pub fn is_editing(&self) -> bool {
        self.editing
    }

    /// Move the field cursor to the next/previous visible field. No-op while
    /// editing (arrows then act within the field).
    pub fn field_next(&mut self) {
        if self.editing {
            return;
        }
        let fields = self.visible_fields();
        let i = fields.iter().position(|f| *f == self.field).unwrap_or(0);
        self.field = fields[(i + 1) % fields.len()];
    }

    pub fn field_prev(&mut self) {
        if self.editing {
            return;
        }
        let fields = self.visible_fields();
        let n = fields.len();
        let i = fields.iter().position(|f| *f == self.field).unwrap_or(0);
        self.field = fields[(i + n - 1) % n];
    }

    /// Put the field cursor on `field` if it is currently visible. Ignored
    /// while editing (the caller ends the edit first) unless it is the field
    /// already being edited.
    pub fn select_field(&mut self, field: RadioField) {
        if self.editing && field != self.field {
            return;
        }
        if self.visible_fields().contains(&field) {
            self.field = field;
        }
    }

    /// Enter edit mode on the selected field (idempotent). Mouse clicks use
    /// this instead of the ENTER toggle so a second click keeps editing.
    pub fn begin_edit(&mut self) {
        self.editing = true;
    }

    /// ENTER: toggle edit mode on the selected field. Leaving edit mode on the
    /// Frequency field commits the pending edit (clamped to `[lo, hi]`).
    pub fn toggle_edit(&mut self, lo: u64, hi: u64) -> Option<CommitResult> {
        if self.editing {
            self.editing = false;
            if self.field == RadioField::Frequency {
                return Some(self.commit_frequency(lo, hi));
            }
        } else {
            self.editing = true;
        }
        None
    }

    /// Esc: cancel editing. On the Frequency field, discards the pending edit.
    pub fn cancel_edit(&mut self) {
        if !self.editing {
            return;
        }
        self.editing = false;
        if self.field == RadioField::Frequency {
            self.freq.cancel();
        }
    }

    /// Left arrow while editing: acts within the selected field.
    pub fn edit_left(&mut self) {
        if !self.editing {
            return;
        }
        match self.field {
            RadioField::Frequency => self.freq.cursor_left(),
            RadioField::Type => self.cycle_type(-1),
            RadioField::Step => self.step_step(-1),
            RadioField::Setting(i) => self.step_setting(i as usize, -1),
            f if Self::is_rec_check(f) => self.toggle_rec(f),
            RadioField::Mute => self.toggle_mute(),
            _ => {}
        }
    }

    /// Right arrow while editing.
    pub fn edit_right(&mut self) {
        if !self.editing {
            return;
        }
        match self.field {
            RadioField::Frequency => self.freq.cursor_right(),
            RadioField::Type => self.cycle_type(1),
            RadioField::Step => self.step_step(1),
            RadioField::Setting(i) => self.step_setting(i as usize, 1),
            f if Self::is_rec_check(f) => self.toggle_rec(f),
            RadioField::Mute => self.toggle_mute(),
            _ => {}
        }
    }

    /// Up arrow while editing (frequency digit value; other fields same as
    /// right for convenience).
    pub fn edit_up(&mut self) {
        if !self.editing {
            return;
        }
        match self.field {
            RadioField::Frequency => self.freq.increment(),
            _ => self.edit_right(),
        }
    }

    /// Down arrow while editing.
    pub fn edit_down(&mut self) {
        if !self.editing {
            return;
        }
        match self.field {
            RadioField::Frequency => self.freq.decrement(),
            _ => self.edit_left(),
        }
    }

    /// Type a digit while editing the Frequency field.
    pub fn edit_type_digit(&mut self, d: u8) {
        if self.editing && self.field == RadioField::Frequency {
            self.freq.type_digit(d);
        }
    }

    /// Zero digits to the right while editing the Frequency field.
    pub fn edit_zero_right(&mut self) {
        if self.editing && self.field == RadioField::Frequency {
            self.freq.zero_right();
        }
    }

    // ── The VFO type and its schema-driven settings (spec 13.3) ─────────

    /// Whether the active type plays audio (the Audio and Mute rows are
    /// shown only then).
    pub fn has_audio(&self) -> bool {
        self.active().type_def().is_none_or(|t| t.plays_audio())
    }

    /// Whether the active VFO is of the ALE type.
    pub fn is_ale(&self) -> bool {
        self.active().vfo_type == crate::vfo::types::ALE
    }

    /// The active type's visible schema fields (none for a type this build
    /// lacks).
    pub fn setting_fields(&self) -> Vec<crate::vfo::types::Field> {
        let v = self.active();
        let Some(t) = v.type_def() else {
            return Vec::new();
        };
        let s = v.type_settings();
        t.schema(&s)
            .visible_fields(&s, false)
            .into_iter()
            .cloned()
            .collect()
    }

    /// The i-th visible schema field.
    pub fn setting_field(&self, i: usize) -> Option<crate::vfo::types::Field> {
        self.setting_fields().into_iter().nth(i)
    }

    /// The i-th field and its current value.
    pub fn setting_value(&self, i: usize) -> Option<(crate::vfo::types::Field, serde_json::Value)> {
        let f = self.setting_field(i)?;
        let v = f.value(&self.active().type_settings()).clone();
        Some((f, v))
    }

    /// Set the i-th field to `value`, then let the type apply its rules.
    pub fn set_setting(&mut self, i: usize, value: serde_json::Value) {
        let Some(f) = self.setting_field(i) else {
            return;
        };
        let v = self.active_mut();
        let mut s = v.type_settings();
        s.insert(f.key.clone(), value);
        if let Some(t) = v.type_def() {
            t.normalize(&mut s, Some(&f.key));
        }
        v.set_type_settings(&s);
        self.clamp_field();
    }

    /// Replace the active VFO's type settings (normalized by its type).
    pub fn set_active_type_settings(&mut self, settings: &crate::vfo::types::Settings) {
        self.active_mut().set_type_settings(settings);
    }

    /// Set the i-th field from typed text (checked by its schema).
    pub fn set_setting_text(&mut self, i: usize, text: &str) -> Result<(), String> {
        let f = self.setting_field(i).ok_or("no such setting")?;
        let v = f.parse(text)?;
        self.set_setting(i, v);
        Ok(())
    }

    /// Step the i-th field by `dir` (choices cycle, numbers step, bools flip).
    pub fn step_setting(&mut self, i: usize, dir: i32) {
        if let Some((f, v)) = self.setting_value(i) {
            self.set_setting(i, f.step(&v, dir));
        }
    }

    /// Whether `f` is a list-like row (Type or a choice setting): Left/Right
    /// change it without edit mode and ENTER opens a picker.
    pub fn is_choice(&self, f: RadioField) -> bool {
        match f {
            RadioField::Type => true,
            RadioField::Setting(i) => self
                .setting_field(i as usize)
                .is_some_and(|f| matches!(f.kind, crate::vfo::types::FieldKind::Choice { .. })),
            _ => false,
        }
    }

    /// Whether `f` is a choice shown as radio buttons (spec 59.7): Left/Right
    /// step it, a click on a button picks it, and no picker opens.
    pub fn is_radio(&self, f: RadioField) -> bool {
        matches!(f, RadioField::Setting(i)
            if self.setting_field(i as usize).is_some_and(|f| f.radio_options().is_some()))
    }

    /// Pick option `opt` of the radio-button setting `i` (a click on it).
    pub fn pick_radio(&mut self, i: usize, opt: usize) {
        let Some(f) = self.setting_field(i) else {
            return;
        };
        let Some(value) = f
            .radio_options()
            .and_then(|(o, _)| o.get(opt))
            .map(|o| o.value.clone())
        else {
            return;
        };
        self.set_setting(i, value);
    }

    /// The panel rows each visible field takes, in `visible_fields()` order:
    /// one, or one per row of radio buttons.
    pub fn field_rows(&self) -> Vec<(RadioField, u16)> {
        let settings = self.setting_fields();
        self.visible_fields()
            .into_iter()
            .map(|f| {
                let rows = match f {
                    RadioField::Setting(i) => {
                        settings.get(i as usize).map_or(1, |s| s.panel_rows())
                    }
                    _ => 1,
                };
                (f, rows)
            })
            .collect()
    }

    /// The rows of the VFO block's content (without its frame).
    pub fn content_rows(&self) -> u16 {
        self.field_rows().iter().map(|(_, n)| n).sum()
    }

    /// The first content row of `field` and its row count (row 0, one row
    /// when it is not shown).
    pub fn field_span(&self, field: RadioField) -> (u16, u16) {
        let mut y = 0;
        for (f, n) in self.field_rows() {
            if f == field {
                return (y, n);
            }
            y += n;
        }
        (0, 1)
    }

    /// Whether `f` is a checkbox setting (toggled at once).
    pub fn is_toggle(&self, f: RadioField) -> bool {
        matches!(f, RadioField::Setting(i)
            if self.setting_field(i as usize)
                .is_some_and(|f| matches!(f.kind, crate::vfo::types::FieldKind::Bool)))
    }

    /// The ids the Type row offers (the selectable types; the current one
    /// first if this build lacks it).
    pub fn type_options(&self) -> Vec<String> {
        let mut ids: Vec<String> = crate::vfo::types::selectable_ids()
            .into_iter()
            .map(str::to_string)
            .collect();
        let cur = &self.active().vfo_type;
        if !ids.contains(cur) {
            ids.insert(0, cur.clone());
        }
        ids
    }

    /// The Type row's text: the id, `?NAVTEX` when this build lacks it.
    pub fn type_label(&self) -> String {
        let v = self.active();
        match crate::vfo::types::lookup(&v.vfo_type) {
            Some(t) if t.availability() == crate::vfo::types::Availability::Ok => {
                v.vfo_type.clone()
            }
            Some(_) => format!("{} (unavailable)", v.vfo_type),
            None => format!("?{}", v.vfo_type),
        }
    }

    /// Switch the active VFO to type `id` (only selectable types; locked
    /// while recording, since the outputs depend on it).
    pub fn set_type(&mut self, id: &str) {
        if self.active().recording || crate::vfo::types::usable(id).is_none() {
            return;
        }
        self.active_mut().switch_type(id);
        self.clamp_field();
    }

    /// Change a list-like or checkbox row by `dir` without edit mode
    /// (Left/Right, the wheel).
    pub fn edit_toggle_dir(&mut self, f: RadioField, dir: i32) {
        match f {
            RadioField::Type => self.cycle_type(dir),
            RadioField::Step => self.step_step(dir),
            RadioField::Setting(i) => self.step_setting(i as usize, dir),
            _ => {}
        }
    }

    /// ENTER / a click on a checkbox setting flips it.
    pub fn edit_toggle(&mut self, f: RadioField) {
        self.edit_toggle_dir(f, 1);
    }

    /// Step the Type row through the selectable types.
    pub fn cycle_type(&mut self, dir: i32) {
        let opts = self.type_options();
        let n = opts.len() as i32;
        let i = opts
            .iter()
            .position(|o| *o == self.active().vfo_type)
            .unwrap_or(0) as i32;
        let next = opts[((i + dir) % n + n) as usize % opts.len()].clone();
        self.set_type(&next);
    }

    /// Step the active VFO's tuning step through the offered steps.
    pub fn step_step(&mut self, dir: i32) {
        self.active_mut().step_step(dir);
    }

    /// All VFOs, in order (Master first).
    pub fn vfos(&self) -> &[Vfo] {
        &self.vfos
    }

    /// Index of the active VFO.
    pub fn active_index(&self) -> usize {
        self.active
    }

    /// The active VFO.
    pub fn active(&self) -> &Vfo {
        &self.vfos[self.active]
    }

    fn active_mut(&mut self) -> &mut Vfo {
        &mut self.vfos[self.active]
    }

    /// The frequency editor bound to the active VFO.
    pub fn freq(&self) -> &FreqEntry {
        &self.freq
    }

    pub fn freq_mut(&mut self) -> &mut FreqEntry {
        &mut self.freq
    }

    /// Set the active VFO by index (clamped).
    pub fn set_active(&mut self, idx: usize) {
        if idx < self.vfos.len() {
            self.active = idx;
            // Rebind the editor to the newly active VFO's frequency.
            self.freq = FreqEntry::new(self.vfos[idx].frequency_hz);
        }
    }

    /// Cycle the active demod mode forward, applying mode defaults.
    pub fn next_mode(&mut self) {
        let m = self.active().mode.next();
        self.active_mut().set_mode(m);
        self.clamp_field();
    }

    /// Cycle the active demod mode backward, applying mode defaults.
    pub fn prev_mode(&mut self) {
        let m = self.active().mode.prev();
        self.active_mut().set_mode(m);
        self.clamp_field();
    }

    /// Set the active VFO's mode directly.
    pub fn set_mode(&mut self, mode: Mode) {
        self.active_mut().set_mode(mode);
        self.clamp_field();
    }

    // ── Audio output device selection (per-VFO) ──────────────────────────

    /// Set the list of available audio output options (from enumeration). The
    /// system default is implicit at option index 0.
    pub fn set_audio_options(&mut self, options: Vec<crate::engine::audio::OutputOption>) {
        self.audio_options = options;
    }

    /// The option labels for the audio picker: "Default" (index 0) followed by
    /// each option's friendly label, in order.
    pub fn audio_option_labels(&self) -> Vec<String> {
        let mut v = Vec::with_capacity(self.audio_options.len() + 1);
        v.push("Default".to_string());
        v.extend(self.audio_options.iter().map(|o| o.label.clone()));
        v
    }

    /// The option index currently selected for the active VFO (0 = default,
    /// else the matching option's position + 1). A persisted target no longer
    /// present resolves to 0 (default) for display while the stored value is
    /// preserved.
    pub fn selected_audio_index(&self) -> usize {
        let stored = &self.active().audio_device;
        match stored {
            None => 0,
            Some(s) => self
                .audio_options
                .iter()
                .position(|o| o.target.to_stored().as_deref() == Some(s.as_str()))
                .map(|i| i + 1)
                .unwrap_or(0),
        }
    }

    /// Apply an audio option index to the active VFO: 0 clears to the system
    /// default, otherwise selects the option at `index - 1` (clamped),
    /// storing its canonical target string.
    pub fn apply_audio_index(&mut self, index: usize) {
        let stored = if index == 0 {
            None
        } else {
            self.audio_options
                .get(index - 1)
                .and_then(|o| o.target.to_stored())
        };
        self.active_mut().audio_device = stored;
    }

    /// Set the active VFO's audio device by its canonical stored string
    /// (`None` = default). Used by tests and config restore.
    pub fn set_active_audio(&mut self, stored: Option<String>) {
        self.active_mut().audio_device = stored;
    }

    /// Quick-cycle the active VFO's audio device by `dir` (+1/-1) across the
    /// option list (Default + options), wrapping.
    pub fn cycle_audio(&mut self, dir: i32) {
        let n = self.audio_options.len() + 1; // +1 for Default
        let cur = self.selected_audio_index() as i32;
        let next = (((cur + dir) % n as i32 + n as i32) % n as i32) as usize;
        self.apply_audio_index(next);
    }

    /// Ensure the field cursor points at a currently-visible field (e.g. after
    /// leaving CW mode hides the CwTone field).
    fn clamp_field(&mut self) {
        let fields = self.visible_fields();
        if !fields.contains(&self.field) {
            self.field = RadioField::Frequency;
            self.editing = false;
        }
    }

    /// Apply a bookmark's demod settings to the active VFO: the mode (with
    /// its defaults), then the saved bandwidth (floored at the mode minimum),
    /// CW tone (clamped like the CW field) and AM AGC. Any edit in progress
    /// is abandoned.
    pub fn apply_settings(
        &mut self,
        mode: Mode,
        bandwidth_hz: f64,
        cw_tone_hz: f64,
        am_agc: crate::vfo::model::AmAgcMode,
    ) {
        self.editing = false;
        self.freq.cancel();
        let v = self.active_mut();
        v.set_mode(mode);
        if bandwidth_hz > 0.0 {
            v.bandwidth_hz = bandwidth_hz.max(mode.min_bandwidth());
        }
        v.cw_tone_hz = clamp_cw_tone(cw_tone_hz);
        v.am_agc = am_agc;
        self.clamp_field();
    }

    /// Apply a type and (some of) its settings to the active VFO: a
    /// bookmark, a scheduled job, a minimized file (spec 13.7). The type is
    /// switched first; each given setting that differs is then set in schema
    /// order with the type's rules (Voice: a new mode resets bandwidth and
    /// snap before the bookmark's bandwidth is applied); settings not given
    /// (snap) keep the VFO's. Returns false, changing nothing, when the type
    /// is not usable in this build or the VFO records as another type. Any
    /// edit in progress is abandoned.
    pub fn apply_type_settings(
        &mut self,
        vfo_type: &str,
        settings: &crate::vfo::types::Settings,
    ) -> bool {
        let Some(t) = crate::vfo::types::usable(vfo_type) else {
            return false;
        };
        if self.active().recording && self.active().vfo_type != vfo_type {
            return false;
        }
        self.editing = false;
        self.freq.cancel();
        let v = self.active_mut();
        v.switch_type(vfo_type);
        let mut s = v.type_settings();
        for f in t.schema(settings).fields {
            if let Some(val) = settings.get(&f.key)
                && s.get(&f.key) != Some(val)
            {
                s.insert(f.key.clone(), val.clone());
                t.normalize(&mut s, Some(&f.key));
            }
        }
        for (k, val) in settings {
            s.entry(k.clone()).or_insert_with(|| val.clone());
        }
        t.normalize(&mut s, None);
        v.set_type_settings(&s);
        self.clamp_field();
        true
    }

    /// Set the active VFO's absolute frequency and rebind the editor.
    pub fn active_mut_freq(&mut self, hz: u64) {
        self.active_mut().frequency_hz = hz;
        self.freq.retune(hz);
    }

    /// Commit the pending frequency edit to the active VFO, clamping to the
    /// band `[lo, hi]`. Returns the commit result (incl. out-of-bounds flag).
    pub fn commit_frequency(&mut self, lo: u64, hi: u64) -> CommitResult {
        let r = self.freq.commit(lo, hi);
        self.active_mut().frequency_hz = r.hz;
        r
    }

    /// The source center moved from `old_center` to `new_center` (spec
    /// 37.2): every VFO keeps its absolute frequency, and those the span no
    /// longer covers are out of span; except the active VFO, which is kept in
    /// span: when it would leave it, it moves with the center (keeping its
    /// offset, the rule before 1.0.0). `rate_hz` is the effective rate.
    /// Rebinds the active VFO's frequency editor unless it is mid-edit.
    pub fn center_moved(&mut self, old_center: u64, new_center: u64, rate_hz: f64) {
        let v = &mut self.vfos[self.active];
        if !v.in_span(new_center, rate_hz) {
            let nf = v.frequency_hz as i64 + (new_center as i64 - old_center as i64);
            v.frequency_hz = nf.max(0) as u64;
        }
        if !self.freq.is_dirty() {
            self.freq.retune(self.vfos[self.active].frequency_hz);
        }
    }

    /// Pan (spec 59.5): every VFO moves by `delta_hz` with the spectrum,
    /// keeping its place on screen; recording, job and DSC VFOs too (the
    /// user's decision, 2026-12-07).
    pub fn shift_all(&mut self, delta_hz: i64) {
        for v in &mut self.vfos {
            v.frequency_hz = (v.frequency_hz as i64 + delta_hz).max(0) as u64;
        }
        if !self.freq.is_dirty() {
            self.freq.retune(self.vfos[self.active].frequency_hz);
        }
    }

    // ── The VFO collection (1.0.0, spec 37.1, 37.3) ──────────────────────

    /// The VFO named `name` (case-insensitive).
    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.vfos
            .iter()
            .position(|v| v.name.eq_ignore_ascii_case(name.trim()))
    }

    /// Whether another VFO may be added.
    pub fn can_add(&self) -> bool {
        self.vfos.len() < MAX_VFOS
    }

    /// `name` checked as a VFO's new name (trimmed): 1 to 16 characters,
    /// not `Master`, not another VFO's (`except` is the VFO being renamed).
    pub fn check_name(&self, name: &str, except: Option<usize>) -> Result<String, String> {
        let n = name.trim();
        if n.is_empty() {
            return Err("A VFO needs a name".into());
        }
        if n.chars().count() > MAX_NAME {
            return Err(format!("At most {MAX_NAME} characters"));
        }
        if n.eq_ignore_ascii_case(MASTER) {
            return Err("Master is the first VFO's name".into());
        }
        if n.starts_with(crate::schedule::job::OWN) {
            return Err(format!("{} is for jobs", crate::schedule::job::OWN));
        }
        match self.index_of(n) {
            Some(i) if Some(i) != except => Err(format!("{n} exists already")),
            _ => Ok(n.to_string()),
        }
    }

    /// A name for a new VFO: `VFO 2`, `VFO 3`... (the first free one).
    pub fn proposed_name(&self) -> String {
        (2..)
            .map(|i| format!("VFO {i}"))
            .find(|n| self.index_of(n).is_none())
            .unwrap_or_default()
    }

    /// Add a VFO named `name` with the active VFO's type and settings, 1.5
    /// bandwidths above it (below when that is out of span, the center when
    /// neither fits), enabled, unmuted, on the default output, and make it
    /// active (spec 37.3). Its index.
    pub fn add_vfo(&mut self, name: &str, center_hz: u64, rate_hz: f64) -> Result<usize, String> {
        if !self.can_add() {
            return Err(format!("At most {MAX_VFOS} VFOs"));
        }
        let name = self.check_name(name, None)?;
        let src = self.active();
        let mut v = src.clone();
        v.name = name;
        v.enabled = true;
        v.collapsed = false;
        v.recording = false;
        v.muted = false;
        v.volume = 1.0;
        v.audio_device = None;
        let step = (src.bandwidth() * 1.5).round().max(1.0) as u64;
        let above = src.frequency_hz.saturating_add(step);
        let below = src.frequency_hz.saturating_sub(step);
        v.frequency_hz = [above, below]
            .into_iter()
            .find(|&f| crate::vfo::model::fits_span(f, v.channel_extent(), center_hz, rate_hz))
            .unwrap_or(center_hz);
        v.frequency_hz = crate::vfo::model::snap(v.frequency_hz, v.snap());
        self.vfos.push(v);
        let i = self.vfos.len() - 1;
        self.set_active(i);
        self.field = RadioField::Frequency;
        self.editing = false;
        Ok(i)
    }

    /// Add a VFO for job `job`'s run (`VFO: (own)`, spec 37.7): named
    /// after `base` (the bookmark; ` (2)`... when the name is taken), tuned
    /// to `hz`, enabled, unmuted, on the default output, folded, at the end
    /// of the panel and not made active. The caller sets its type. Its
    /// index.
    pub fn add_job_vfo(&mut self, base: &str, job: u64, hz: u64) -> Result<usize, String> {
        if !self.can_add() {
            return Err(format!("At most {MAX_VFOS} VFOs"));
        }
        let name = self.name_from(base);
        let mut v = Vfo::new(name, hz, crate::vfo::model::Mode::Nfm);
        v.collapsed = true;
        v.job = Some(job);
        self.vfos.push(v);
        Ok(self.vfos.len() - 1)
    }

    /// A free VFO name made from `base` (a bookmark's name): trimmed to
    /// the name limit, ` (2)`, ` (3)`... added when taken; `Job` for a
    /// blank or `Master` base.
    pub fn name_from(&self, base: &str) -> String {
        let b = base.trim();
        let b = if b.is_empty() || b.eq_ignore_ascii_case(MASTER) {
            "Job"
        } else {
            b
        };
        let cut = |s: &str, n: usize| -> String { s.chars().take(n).collect::<String>() };
        let first = cut(b, MAX_NAME).trim_end().to_string();
        if self.index_of(&first).is_none() {
            return first;
        }
        (2..)
            .map(|i| {
                let tail = format!(" ({i})");
                let keep = MAX_NAME.saturating_sub(tail.chars().count());
                format!("{}{tail}", cut(b, keep).trim_end())
            })
            .find(|n| self.index_of(n).is_none())
            .unwrap_or_default()
    }

    /// The index of the VFO made for job `job`.
    pub fn job_vfo(&self, job: u64) -> Option<usize> {
        self.vfos.iter().position(|v| v.job == Some(job))
    }

    /// Remove VFO `idx` (never Master). An active VFO removed hands the
    /// active role to Master.
    pub fn remove_vfo(&mut self, idx: usize) -> Result<Vfo, String> {
        if idx == 0 || idx >= self.vfos.len() {
            return Err("Master cannot be removed".into());
        }
        let v = self.vfos.remove(idx);
        if self.active == idx {
            self.set_active(0);
        } else if self.active > idx {
            self.active -= 1;
        }
        self.clamp_field();
        Ok(v)
    }

    /// Rename VFO `idx` (never Master). The old name.
    pub fn rename_vfo(&mut self, idx: usize, name: &str) -> Result<String, String> {
        if idx == 0 || idx >= self.vfos.len() {
            return Err("Master cannot be renamed".into());
        }
        let name = self.check_name(name, Some(idx))?;
        Ok(std::mem::replace(&mut self.vfos[idx].name, name))
    }

    /// Enable or disable VFO `idx`; disabling ends its recording.
    pub fn set_enabled(&mut self, idx: usize, on: bool) {
        if let Some(v) = self.vfos.get_mut(idx) {
            v.enabled = on;
            if !on {
                v.recording = false;
            }
        }
    }

    /// Set VFO `idx`'s volume (0.0..=1.0, on a 10 % grid).
    pub fn set_volume(&mut self, idx: usize, volume: f32) {
        if let Some(v) = self.vfos.get_mut(idx) {
            v.volume = (volume.clamp(0.0, 1.0) * 10.0).round() / 10.0;
        }
    }

    /// Fold or unfold VFO `idx`'s block.
    pub fn set_collapsed(&mut self, idx: usize, collapsed: bool) {
        if let Some(v) = self.vfos.get_mut(idx) {
            v.collapsed = collapsed;
        }
    }

    /// Make the next (`dir` > 0) or previous VFO active, wrapping (`v` /
    /// `V`, spec 37.2).
    pub fn cycle_active(&mut self, dir: i32) {
        let n = self.vfos.len() as i32;
        let i = (self.active as i32 + dir.signum()).rem_euclid(n);
        self.set_active(i as usize);
        self.editing = false;
        self.clamp_field();
    }

    /// Replace the VFOs with `vfos` (Master first; a profile load) and make
    /// `active` active (Master when out of range).
    pub fn set_vfos(&mut self, vfos: Vec<Vfo>, active: usize) {
        if vfos.is_empty() {
            return;
        }
        self.vfos = vfos;
        self.vfos.truncate(MAX_VFOS);
        self.active = 0;
        self.editing = false;
        self.set_active(active.min(self.vfos.len() - 1));
        self.clamp_field();
    }
}

/// At most this many VFOs, Master and a job's own included (spec 37.1).
pub const MAX_VFOS: usize = 12;
/// The longest VFO name.
pub const MAX_NAME: usize = 16;
/// The first VFO's fixed name.
pub const MASTER: &str = "Master";

#[cfg(test)]
mod tests {
    #[test]
    fn recorder_fields_follow_audio_in_order() {
        let r = RadioModule::new(100_000_000);
        let f = r.visible_fields();
        let n = f.len();
        assert_eq!(
            &f[n - 10..],
            &[
                RadioField::Audio,
                RadioField::Volume,
                RadioField::Mute,
                RadioField::RecNative,
                RadioField::RecBaseband,
                RadioField::RecMinimize,
                RadioField::RecName,
                RadioField::RecDir,
                RadioField::Record,
                RadioField::AddVfo,
            ]
        );
    }

    #[test]
    fn recording_choices_toggle_and_lock_while_recording() {
        let mut r = RadioModule::new(100_000_000);
        let rec = r.active().rec;
        assert!(
            rec.native && !rec.baseband && !rec.minimize,
            "default Native"
        );
        r.toggle_rec(RadioField::RecBaseband);
        r.toggle_rec(RadioField::RecMinimize);
        assert!(r.active().rec.baseband && r.active().rec.minimize);
        r.toggle_recording();
        r.toggle_rec(RadioField::RecNative);
        assert!(r.active().rec.native, "locked while recording");
        r.stop_recording();
        r.toggle_rec(RadioField::RecNative);
        assert!(!r.active().rec.native);
    }

    #[test]
    fn recording_choices_are_kept_per_type() {
        use crate::vfo::types::test_type;
        let mut r = RadioModule::new(100_000_000);
        r.toggle_rec(RadioField::RecBaseband);
        r.set_type(test_type::ID);
        assert_eq!(r.active().rec, crate::record::RecChoice::default());
        r.toggle_rec(RadioField::RecMinimize);
        r.set_type("Voice");
        assert!(r.active().rec.baseband && !r.active().rec.minimize);
        r.set_type(test_type::ID);
        assert!(r.active().rec.minimize && !r.active().rec.baseband);
    }

    #[test]
    fn blank_template_falls_back_to_the_sdrpp_default() {
        let mut r = RadioModule::new(100_000_000);
        r.set_rec_template("  $n_$t  ");
        assert_eq!(r.active().rec_template, "$n_$t");
        r.set_rec_template("");
        assert_eq!(
            r.active().rec_template,
            crate::record::naming::DEFAULT_TEMPLATE
        );
    }

    use super::*;

    /// A cpal-device audio option for tests.
    fn cpal_opt(name: &str) -> crate::engine::audio::OutputOption {
        crate::engine::audio::OutputOption {
            label: name.to_string(),
            target: crate::engine::audio_target::AudioTarget::CpalDevice(name.to_string()),
        }
    }

    #[test]
    fn starts_with_one_master_vfo_active() {
        let r = RadioModule::new(100_000_000);
        assert_eq!(r.vfos().len(), 1);
        assert!(r.active().is_master());
        assert_eq!(r.active_index(), 0);
        assert_eq!(r.freq().committed_hz(), 100_000_000);
    }

    #[test]
    fn audio_option_labels_prepend_default() {
        let mut r = RadioModule::new(100_000_000);
        r.set_audio_options(vec![cpal_opt("Speakers"), cpal_opt("USB Out")]);
        assert_eq!(
            r.audio_option_labels(),
            vec!["Default", "Speakers", "USB Out"],
            "index 0 is the system default (None)"
        );
    }

    #[test]
    fn selected_audio_index_maps_to_device_name() {
        let mut r = RadioModule::new(100_000_000);
        r.set_audio_options(vec![cpal_opt("Speakers"), cpal_opt("USB Out")]);
        assert_eq!(r.selected_audio_index(), 0);
        r.set_active_audio(Some("USB Out".to_string()));
        assert_eq!(r.active().audio_device.as_deref(), Some("USB Out"));
        assert_eq!(r.selected_audio_index(), 2);
    }

    #[test]
    fn apply_audio_index_sets_default_for_zero_and_named_otherwise() {
        let mut r = RadioModule::new(100_000_000);
        r.set_audio_options(vec![cpal_opt("Speakers"), cpal_opt("USB Out")]);
        r.apply_audio_index(1);
        assert_eq!(r.active().audio_device.as_deref(), Some("Speakers"));
        r.apply_audio_index(0);
        assert_eq!(r.active().audio_device, None, "index 0 clears to default");
    }

    #[test]
    fn apply_audio_index_stores_pipewire_canonical_string() {
        use crate::engine::audio::OutputOption;
        use crate::engine::audio_target::AudioTarget;
        let mut r = RadioModule::new(100_000_000);
        r.set_audio_options(vec![OutputOption {
            label: "VirtualSink (PipeWire)".into(),
            target: AudioTarget::PipeWireSink("VirtualSink".into()),
        }]);
        r.apply_audio_index(1);
        assert_eq!(
            r.active().audio_device.as_deref(),
            Some("pw:VirtualSink"),
            "PipeWire sink stores with the pw: prefix"
        );
        assert_eq!(
            r.selected_audio_index(),
            1,
            "and resolves back to its index"
        );
    }

    #[test]
    fn mute_is_a_field_after_audio_and_toggles_only_the_active_vfo() {
        let mut r = RadioModule::new(100_000_000);
        let f = r.visible_fields();
        let a = f.iter().position(|x| *x == RadioField::Audio).unwrap();
        assert_eq!(f[a + 1], RadioField::Volume);
        assert_eq!(f[a + 2], RadioField::Mute);
        r.toggle_mute();
        assert!(r.active().muted);
        r.select_field(RadioField::Mute);
        r.begin_edit();
        r.edit_left();
        assert!(!r.active().muted, "Left/Right toggle it while editing");
        r.set_muted(true);
        assert!(r.active().muted);
        assert!(!r.active().recording, "mute leaves the recorder alone");
    }

    #[test]
    fn cycle_audio_wraps_through_default_and_named() {
        let mut r = RadioModule::new(100_000_000);
        r.set_audio_options(vec![cpal_opt("Speakers")]);
        assert_eq!(r.selected_audio_index(), 0);
        r.cycle_audio(1);
        assert_eq!(r.active().audio_device.as_deref(), Some("Speakers"));
        r.cycle_audio(1);
        assert_eq!(r.active().audio_device, None, "wraps back to Default");
        r.cycle_audio(-1);
        assert_eq!(r.active().audio_device.as_deref(), Some("Speakers"));
    }

    #[test]
    fn next_prev_mode_cycles_and_applies_defaults() {
        let mut r = RadioModule::new(100_000_000);
        assert_eq!(r.active().mode, Mode::Nfm);
        r.next_mode();
        assert_eq!(r.active().mode, Mode::Wfm);
        assert_eq!(r.active().bandwidth_hz, Mode::Wfm.default_bandwidth());
        r.prev_mode();
        assert_eq!(r.active().mode, Mode::Nfm);
    }

    #[test]
    fn commit_frequency_updates_active_vfo() {
        let mut r = RadioModule::new(100_000_000);
        // Edit via the frequency entry, then commit.
        r.freq_mut().increment(); // +1 kHz at default cursor
        let res = r.commit_frequency(0, 2_000_000_000);
        assert_eq!(res.hz, 100_001_000);
        assert_eq!(r.active().frequency_hz, 100_001_000);
        assert!(!res.out_of_bounds);
    }

    #[test]
    fn apply_settings_sets_mode_bandwidth_tone_and_agc() {
        use crate::vfo::model::AmAgcMode;
        let mut r = RadioModule::new(100_000_000);
        r.apply_settings(Mode::Cw, 300.0, 650.0, AmAgcMode::Off);
        let v = r.active();
        assert_eq!(v.mode, Mode::Cw);
        assert_eq!(v.bandwidth_hz, 300.0);
        assert_eq!(v.cw_tone_hz, 650.0);
        assert_eq!(
            v.snap_hz,
            Mode::Cw.default_snap_hz(),
            "mode defaults applied"
        );
        r.apply_settings(Mode::Am, 0.0, 800.0, AmAgcMode::Carrier);
        assert_eq!(
            r.active().bandwidth_hz,
            10_000.0,
            "0 keeps the mode default"
        );
        assert_eq!(r.active().am_agc, AmAgcMode::Carrier);
    }

    #[test]
    fn commit_out_of_bounds_clamps_and_flags() {
        let mut r = RadioModule::new(100_000_000);
        r.freq_mut().cancel();
        // Force the editor above the band.
        for _ in 0..3 {
            r.freq_mut().increment();
        }
        let res = r.commit_frequency(0, 100_000_500);
        assert!(res.out_of_bounds);
        assert_eq!(res.hz, 100_000_500);
        assert_eq!(r.active().frequency_hz, 100_000_500);
    }

    #[test]
    fn set_active_rebinds_frequency_editor() {
        // With a single VFO, set_active(0) rebinds to its frequency.
        let mut r = RadioModule::new(145_000_000);
        r.freq_mut().increment();
        assert!(r.freq().is_dirty());
        r.set_active(0);
        assert!(!r.freq().is_dirty(), "rebinding clears the pending edit");
        assert_eq!(r.freq().committed_hz(), 145_000_000);
    }

    #[test]
    fn the_voice_mode_is_three_rows_of_radio_buttons() {
        let mut r = RadioModule::new(100_000_000);
        assert!(r.is_radio(RadioField::MODE));
        assert!(!r.is_radio(RadioField::BANDWIDTH));
        assert!(!r.is_radio(RadioField::Type));
        // Freq, Type, then Mode's 7 buttons in rows of 3.
        assert_eq!(r.field_span(RadioField::MODE), (2, 3));
        assert_eq!(r.field_span(RadioField::BANDWIDTH), (5, 1));
        let fields = r.visible_fields().len() as u16;
        assert_eq!(r.content_rows(), fields + 2);
        r.pick_radio(0, 6);
        assert_eq!(r.active().mode, Mode::Cw);
        assert_eq!(
            r.active().bandwidth_hz,
            200.0,
            "a mode change resets as before"
        );
        r.pick_radio(0, 7); // no such option
        assert_eq!(r.active().mode, Mode::Cw);
    }

    #[test]
    fn field_cursor_cycles_visible_fields() {
        let mut r = RadioModule::new(100_000_000);
        assert_eq!(r.field(), RadioField::Frequency);
        r.field_next();
        assert_eq!(r.field(), RadioField::Type);
        r.field_next();
        assert_eq!(r.field(), RadioField::MODE);
        r.field_next();
        assert_eq!(r.field(), RadioField::BANDWIDTH);
        // the front end's Noise blanker, Noise reduction (spec 72.7) and
        // Audio NR (72.9)
        r.field_next();
        r.field_next();
        r.field_next();
        assert_eq!(r.field(), RadioField::Setting(4));
        r.field_next();
        assert_eq!(r.field(), RadioField::Step);
        r.field_next();
        // NFM: no CwTone, so next is Audio, Volume, Mute, then the
        // recorder and [Add VFO].
        assert_eq!(r.field(), RadioField::Audio);
        r.field_next();
        assert_eq!(r.field(), RadioField::Volume);
        r.field_next();
        assert_eq!(r.field(), RadioField::Mute);
        for _ in 0..6 {
            r.field_next();
        }
        assert_eq!(r.field(), RadioField::Record);
        r.field_next();
        assert_eq!(r.field(), RadioField::AddVfo);
        r.field_next();
        assert_eq!(r.field(), RadioField::Frequency, "wraps");
    }

    #[test]
    fn cw_tone_steps_up_to_3000_hz_and_clamps() {
        use crate::vfo::model::AmAgcMode;
        let mut r = RadioModule::new(100_000_000);
        r.apply_settings(Mode::Cw, 200.0, 2_995.0, AmAgcMode::Off);
        assert_eq!(r.active().cw_tone_hz, 2_995.0, "above SDR++'s 1250 Hz");
        r.step_setting(2, 1);
        assert_eq!(r.active().cw_tone_hz, 3_000.0, "clamped at the top");
        r.apply_settings(Mode::Cw, 200.0, 5_000.0, AmAgcMode::Off);
        assert_eq!(r.active().cw_tone_hz, 3_000.0);
        r.apply_settings(Mode::Cw, 200.0, 100.0, AmAgcMode::Off);
        assert_eq!(r.active().cw_tone_hz, 250.0, "floor unchanged");
    }

    #[test]
    fn cw_tone_field_only_present_in_cw() {
        let mut r = RadioModule::new(100_000_000);
        let has_tone = |r: &RadioModule| r.setting_fields().iter().any(|f| f.key == "cw_tone_hz");
        assert!(!has_tone(&r));
        r.set_mode(Mode::Cw);
        assert!(has_tone(&r));
        assert!(r.visible_fields().contains(&RadioField::CW_TONE));
    }

    #[test]
    fn enter_toggles_edit_and_commits_frequency_on_exit() {
        let mut r = RadioModule::new(100_000_000);
        assert!(!r.is_editing());
        // Enter edit on Frequency.
        assert!(r.toggle_edit(0, 2_000_000_000).is_none());
        assert!(r.is_editing());
        // Edit a digit; stays pending.
        r.edit_up();
        assert!(r.freq().is_dirty());
        assert_eq!(r.active().frequency_hz, 100_000_000, "not retuned yet");
        // Enter again: leaves edit mode and commits.
        let res = r.toggle_edit(0, 2_000_000_000).expect("commit on exit");
        assert!(!r.is_editing());
        assert_eq!(res.hz, r.active().frequency_hz);
        assert_ne!(r.active().frequency_hz, 100_000_000, "committed");
    }

    #[test]
    fn field_nav_suppressed_while_editing() {
        let mut r = RadioModule::new(100_000_000);
        r.toggle_edit(0, 2_000_000_000); // editing Frequency
        r.field_next();
        assert_eq!(
            r.field(),
            RadioField::Frequency,
            "cannot change field while editing"
        );
    }

    #[test]
    fn esc_cancels_frequency_edit() {
        let mut r = RadioModule::new(100_000_000);
        r.toggle_edit(0, 2_000_000_000);
        r.edit_up();
        r.cancel_edit();
        assert!(!r.is_editing());
        assert!(!r.freq().is_dirty());
    }

    #[test]
    fn editing_mode_field_cycles_demod() {
        let mut r = RadioModule::new(100_000_000);
        r.field_next(); // Type
        r.field_next(); // Mode
        assert_eq!(r.field(), RadioField::MODE);
        r.toggle_edit(0, 2_000_000_000);
        assert_eq!(r.active().mode, Mode::Nfm);
        r.edit_right();
        assert_eq!(r.active().mode, Mode::Wfm);
        r.edit_left();
        assert_eq!(r.active().mode, Mode::Nfm);
    }

    #[test]
    fn cw_bandwidth_steps_by_100_hz_down_to_100_hz() {
        let mut r = RadioModule::new(7_000_000);
        r.set_mode(Mode::Cw);
        r.select_field(RadioField::BANDWIDTH);
        assert_eq!(r.field(), RadioField::BANDWIDTH);
        assert_eq!(r.active().bandwidth_hz, 200.0);
        r.toggle_edit(0, 2_000_000_000);
        r.edit_right();
        assert_eq!(r.active().bandwidth_hz, 300.0);
        r.edit_left();
        r.edit_left();
        assert_eq!(r.active().bandwidth_hz, 100.0);
        r.edit_left();
        assert_eq!(r.active().bandwidth_hz, 100.0, "floor is 100 Hz");
    }

    #[test]
    fn editing_bandwidth_and_step_steps() {
        let mut r = RadioModule::new(100_000_000);
        // Go to Bandwidth (Frequency, Type, Mode, Bandwidth).
        r.field_next();
        r.field_next();
        r.field_next();
        assert_eq!(r.field(), RadioField::BANDWIDTH);
        let bw0 = r.active().bandwidth_hz;
        r.toggle_edit(0, 2_000_000_000);
        r.edit_right();
        assert!(r.active().bandwidth_hz > bw0);
        r.toggle_edit(0, 2_000_000_000); // leave edit (not frequency -> no commit)

        // Step: NFM's is 2.5 kHz; the next offered is 5 kHz.
        r.select_field(RadioField::Step);
        assert_eq!(r.active().step_hz(), 2_500);
        r.edit_toggle_dir(RadioField::Step, 1);
        assert_eq!(r.active().step_hz(), 5_000);
        assert_eq!(r.active().snap(), 5_000, "Voice snaps to its step");
    }

    #[test]
    fn the_step_is_kept_per_voice_mode_and_per_type() {
        let mut r = RadioModule::new(100_000_000);
        r.set_mode(Mode::Am);
        assert_eq!(r.active().step_hz(), 1_000, "SDR++: AM 1 kHz");
        r.step_step(1);
        assert_eq!(r.active().step_hz(), 2_500);
        r.set_mode(Mode::Usb);
        assert_eq!(r.active().step_hz(), 100, "SDR++: USB 100 Hz");
        r.set_mode(Mode::Am);
        assert_eq!(r.active().step_hz(), 2_500, "AM's own step came back");
        r.cycle_type(1);
        assert!(!r.active().is_voice());
        assert_eq!(r.active().step_hz(), 100, "other types: 100 Hz");
        r.step_step(-1);
        assert_eq!(r.active().step_hz(), 50);
        assert!(
            !r.active().type_settings().contains_key("step_hz"),
            "not a type setting (bookmarks, DSP)"
        );
        // Saved with the VFO and back.
        let e = r.active().to_entry();
        let v = Vfo::from_entry("Master", &e);
        assert_eq!(v.step_hz(), 50);
        let mut v = v;
        v.switch_type("Voice");
        assert_eq!(v.step_hz(), 2_500, "AM's step survived the type switch");
    }

    const RATE: f64 = 2_000_000.0;

    /// Master (NFM) at `hz` plus `names` added after it, Master active.
    fn with_vfos(hz: u64, names: &[&str]) -> RadioModule {
        let mut r = RadioModule::new(hz);
        for n in names {
            r.add_vfo(n, hz, RATE).unwrap();
        }
        r.set_active(0);
        r
    }

    #[test]
    fn a_center_change_keeps_the_frequencies_and_the_active_vfo_in_span() {
        let mut r = with_vfos(100_000_000, &["B"]);
        let b = r.vfos()[1].frequency_hz;
        // 300 kHz up: both still in a 2 MHz span, nobody moves
        r.center_moved(100_000_000, 100_300_000, RATE);
        assert_eq!(r.active().frequency_hz, 100_000_000);
        assert_eq!(r.vfos()[1].frequency_hz, b);
        assert_eq!(r.freq().committed_hz(), 100_000_000);
        // 5 MHz up: B goes out of span and stays put; the active VFO would
        // leave it too, so it moves with the center (keeping its offset)
        r.center_moved(100_300_000, 105_300_000, RATE);
        assert_eq!(r.vfos()[1].frequency_hz, b, "absolute");
        assert!(!r.vfos()[1].in_span(105_300_000, RATE));
        assert_eq!(r.active().frequency_hz, 105_000_000);
        assert_eq!(r.freq().committed_hz(), 105_000_000, "editor rebinds");
    }

    #[test]
    fn a_center_change_does_not_clobber_a_pending_edit() {
        let mut r = RadioModule::new(100_000_000);
        r.freq_mut().increment();
        r.center_moved(100_000_000, 110_000_000, RATE);
        assert!(r.freq().is_dirty(), "mid-edit frequency editor preserved");
    }

    #[test]
    fn the_span_is_045_of_the_rate_each_side_and_counts_the_sideband() {
        let mut v = Vfo::new("x", 100_000_000, Mode::Usb);
        v.bandwidth_hz = 3_000.0;
        assert_eq!(v.channel_extent(), (0.0, 3_000.0));
        // the edge is 900 kHz at 2 MHz; the USB channel ends 3 kHz above
        // the dial: 897 kHz above the center it ends on the edge
        assert!(v.in_span(99_103_000, RATE));
        assert!(
            !v.in_span(99_102_000, RATE),
            "ends 901 kHz above the center"
        );
        v.set_mode(Mode::Lsb);
        v.bandwidth_hz = 3_000.0;
        assert_eq!(v.channel_extent(), (-3_000.0, 0.0));
        v.set_mode(Mode::Am);
        let bw = v.bandwidth_hz;
        assert_eq!(v.channel_extent(), (-bw / 2.0, bw / 2.0));
    }

    #[test]
    fn vfos_are_added_beside_the_active_one_up_to_the_limit() {
        let mut r = RadioModule::new(100_000_000);
        r.set_mode(Mode::Usb);
        let i = r.add_vfo("DSC 8M", 100_000_000, RATE).unwrap();
        assert_eq!((i, r.active_index()), (1, 1), "made active");
        let v = &r.vfos()[1];
        assert_eq!(v.name, "DSC 8M");
        assert_eq!(v.mode, Mode::Usb, "the active VFO's type and settings");
        assert_eq!(v.frequency_hz, 100_000_000 + (v.bandwidth_hz * 1.5) as u64);
        assert!(v.enabled && !v.muted && !v.recording && v.volume == 1.0);
        assert_eq!(r.freq().committed_hz(), v.frequency_hz);
        assert_eq!(r.proposed_name(), "VFO 2");
        r.add_vfo("VFO 2", 100_000_000, RATE).unwrap();
        assert_eq!(r.proposed_name(), "VFO 3");
        r.add_vfo("VFO 3", 100_000_000, RATE).unwrap();
        for n in 4..MAX_VFOS {
            r.add_vfo(&format!("VFO {n}"), 100_000_000, RATE).unwrap();
        }
        assert!(!r.can_add());
        assert!(
            r.add_vfo("one more", 100_000_000, RATE).is_err(),
            "at most 12"
        );
    }

    #[test]
    fn a_new_vfo_goes_below_or_to_the_center_when_above_does_not_fit() {
        let mut r = RadioModule::new(100_895_000);
        // the active VFO near the top edge: above does not fit, below does
        let i = r.add_vfo("B", 100_000_000, RATE).unwrap();
        assert!(r.vfos()[i].frequency_hz < 100_895_000);
        assert!(r.vfos()[i].in_span(100_000_000, RATE));
        // a VFO far outside the span: the new one goes to the center
        let mut r = RadioModule::new(120_000_000);
        let i = r.add_vfo("B", 100_000_000, RATE).unwrap();
        assert_eq!(r.vfos()[i].frequency_hz, 100_000_000);
    }

    #[test]
    fn names_are_checked() {
        let r = with_vfos(100_000_000, &["DSC 8M"]);
        assert!(r.check_name("  ", None).is_err());
        assert!(r.check_name("master", None).is_err(), "reserved");
        assert!(r.check_name("dsc 8m", None).is_err(), "taken, any case");
        assert!(r.check_name("12345678901234567", None).is_err(), "17 chars");
        assert_eq!(r.check_name(" Fax ", None).unwrap(), "Fax");
        assert_eq!(r.check_name("dsc 8M", Some(1)).unwrap(), "dsc 8M", "itself");
    }

    #[test]
    fn rename_remove_and_master_stays() {
        let mut r = with_vfos(100_000_000, &["B", "C"]);
        assert!(r.rename_vfo(0, "X").is_err());
        assert!(r.remove_vfo(0).is_err());
        assert_eq!(r.rename_vfo(1, "Bee").unwrap(), "B");
        assert_eq!(r.index_of("bee"), Some(1));
        // removing a VFO before the active one keeps the same VFO active
        r.set_active(2);
        r.remove_vfo(1).unwrap();
        assert_eq!(r.active().name, "C");
        // removing the active VFO hands the role to Master
        r.remove_vfo(1).unwrap();
        assert_eq!((r.active_index(), r.vfos().len()), (0, 1));
        assert_eq!(r.freq().committed_hz(), 100_000_000);
    }

    #[test]
    fn enable_volume_fold_and_cycle() {
        let mut r = with_vfos(100_000_000, &["B"]);
        r.vfos[1].recording = true;
        r.set_enabled(1, false);
        assert!(
            !r.vfos()[1].enabled && !r.vfos()[1].recording,
            "recording ends"
        );
        r.set_volume(1, 0.44);
        assert_eq!(r.vfos()[1].volume, 0.4);
        r.set_volume(1, 7.0);
        assert_eq!(r.vfos()[1].volume, 1.0);
        r.set_collapsed(1, true);
        assert!(r.vfos()[1].collapsed);
        r.cycle_active(1);
        assert_eq!(r.active().name, "B");
        r.cycle_active(1);
        assert_eq!(r.active().name, "Master", "wraps");
        r.cycle_active(-1);
        assert_eq!(r.active().name, "B");
    }

    #[test]
    fn type_row_switches_types_and_rebuilds_the_setting_rows() {
        use crate::vfo::types::test_type;
        let mut r = RadioModule::new(100_000_000);
        assert_eq!(r.type_label(), "Voice");
        // FAX and DRM are listed only where libfax.so.1 / libdbldrm.so.1 load
        let mut opts = r.type_options();
        for t in ["WSJT", "ALE", "RTTY", "NAVTEX", "DRM"] {
            if opts.last().is_some_and(|o| o == t) {
                opts.pop();
            }
        }
        assert_eq!(opts[..3], ["Voice", test_type::ID, "DSC"]);
        assert_eq!(opts[opts.len() - 2..], ["Digital", "HFDL"]);
        assert!(
            opts[3..opts.len() - 2].iter().all(|o| o == "FAX"),
            "{opts:?}"
        );
        assert!(r.is_choice(RadioField::Type));
        assert!(r.is_choice(RadioField::MODE), "Mode is a choice");
        assert!(!r.is_choice(RadioField::BANDWIDTH));
        r.select_field(RadioField::Volume);
        r.cycle_type(1);
        assert_eq!(r.active().vfo_type, test_type::ID);
        let labels: Vec<String> = r.setting_fields().iter().map(|f| f.label.clone()).collect();
        assert_eq!(labels, ["Speed", "Width"]);
        assert!(!r.has_audio(), "a data type has no Audio / Mute rows");
        assert!(!r.visible_fields().contains(&RadioField::Audio));
        assert_eq!(r.field(), RadioField::Frequency, "Volume row is gone");
        r.step_setting(0, 1);
        assert_eq!(r.active().mode_label(), "Fast");
        r.cycle_type(-1);
        assert_eq!(r.active().vfo_type, "Voice");
        assert!(r.has_audio());
    }

    #[test]
    fn type_is_locked_while_recording_and_unknown_types_show_a_question_mark() {
        let mut r = RadioModule::new(100_000_000);
        r.toggle_recording();
        r.cycle_type(1);
        assert_eq!(r.active().vfo_type, "Voice", "locked while recording");
        r.stop_recording();
        r.active_mut().vfo_type = "STANAG".into();
        assert_eq!(r.type_label(), "?STANAG");
        assert!(r.setting_fields().is_empty());
        assert_eq!(r.type_options()[0], "STANAG");
        r.set_type("STANAG");
        r.cycle_type(1);
        assert_eq!(r.active().vfo_type, "Voice", "can leave an unknown type");
    }

    #[test]
    fn applying_bookmark_settings_resets_by_mode_then_sets_the_rest() {
        use serde_json::json;
        let mut r = RadioModule::new(100_000_000);
        r.active_mut().snap_hz = 12_345;
        let s = json!({"mode": "Usb", "bandwidth_hz": 2400.0, "cw_tone_hz": 700.0})
            .as_object()
            .unwrap()
            .clone();
        assert!(r.apply_type_settings("Voice", &s));
        let v = r.active();
        assert_eq!(
            (v.mode, v.bandwidth_hz, v.cw_tone_hz),
            (Mode::Usb, 2400.0, 700.0)
        );
        assert_eq!(
            v.snap_hz, 100,
            "a new mode resets the snap (not in bookmarks)"
        );
        assert!(
            !r.apply_type_settings("STANAG", &s),
            "unknown type: nothing changes"
        );
        assert!(r.apply_type_settings(crate::vfo::types::test_type::ID, &Default::default()));
        assert_eq!(r.active().vfo_type, "Test");
    }
}
