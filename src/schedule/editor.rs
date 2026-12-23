//! Schedule job editor form (pure).
//!
//! The modal form behind the Schedule module's [Add] and [Edit]. A job is
//! always bookmark-driven: the Bookmark field opens a picker. In a new job,
//! choosing a bookmark fills Start, End and Days from the bookmark's broadcast
//! schedule, which the user may then override; an edited job keeps its own. Times are shown and typed in UTC, or in
//! local time when the module's "Local time" box is checked (`offset_min`);
//! `build()` converts back, so jobs are always stored in UTC. Same uniform
//! field model as the bookmark editor: Up/Down (TAB) move, ENTER edits or
//! activates, Left/Right change a value, Esc reverts an edit then cancels.
//! The action is two radio rows, `( ) Tune only` and `( ) Record`, with
//! `[x] Native` / `[ ] Baseband` under Record (0.2.0, spec 13.8). With
//! "Tune only" the End, Mute and output fields are disabled (skipped, drawn
//! blank/dim): such a job only tunes, once, at its start. "Then" (0.4.11)
//! picks what a Record job leaves the radio on when it ends: None, the
//! previous Tune only job, or another job of the list (Left/Right cycle,
//! ENTER opens a picker). `( ) Turn VFO off` (0.4.38) switches the job's
//! VFO off at its start: it needs no bookmark, and Bookmark, Center, End,
//! the outputs, Mute and Then are disabled. `Group` (0.6.5-b, spec 64)
//! puts the job in a group of the list: Start, End, Days, Repeat and Then
//! are then the group's (shown, not used); leaving the group fills them
//! with the group's.

use super::group::Group;
use super::job::{After, BookmarkRef, Job, JobAction, OWN, Repeat, Tuning};
use super::window::Window;
use crate::bookmarks::editor::EditorButton;
use crate::bookmarks::model::{Bookmark, DAY_LABELS, time_valid};
use crate::ui::text_input::TextInput;

/// The form's fields, in navigation order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedEditorField {
    Bookmark,
    /// The VFO it runs on (1.0.0, spec 37.7).
    Vfo,
    /// `[x]` sets the center when it starts.
    Center,
    /// The fixed center (Hz; empty: the bookmark's frequency).
    CenterAt,
    /// `[Fit] [Bookmark]`.
    CenterTools,
    /// The group it belongs to (spec 64).
    Group,
    Start,
    End,
    Days,
    Repeat,
    /// `( ) Tune only` (radio).
    TuneOnly,
    /// `( ) Turn VFO off` (radio, 0.4.38).
    TurnOff,
    /// `( ) Record` (radio).
    Record,
    /// `[x] Native` under Record.
    RecNative,
    /// `[ ] Baseband` under Record.
    RecBaseband,
    /// The job's recordings folder (0.5.4-b, spec 57): ENTER opens a
    /// prompt with `[Browse…]`; empty: the VFO's folder.
    RecDir,
    /// Mute the VFO while the job runs.
    Mute,
    /// What a Record job tunes to when it ends (0.4.11).
    Then,
    Buttons,
}

impl SchedEditorField {
    pub const ALL: [SchedEditorField; 19] = [
        SchedEditorField::Bookmark,
        SchedEditorField::Vfo,
        SchedEditorField::Center,
        SchedEditorField::CenterAt,
        SchedEditorField::CenterTools,
        SchedEditorField::Group,
        SchedEditorField::Start,
        SchedEditorField::End,
        SchedEditorField::Days,
        SchedEditorField::Repeat,
        SchedEditorField::TuneOnly,
        SchedEditorField::TurnOff,
        SchedEditorField::Record,
        SchedEditorField::RecNative,
        SchedEditorField::RecBaseband,
        SchedEditorField::RecDir,
        SchedEditorField::Mute,
        SchedEditorField::Then,
        SchedEditorField::Buttons,
    ];

    /// Label; time labels name the clock in use.
    pub fn label(self, local: bool) -> &'static str {
        match self {
            SchedEditorField::Bookmark => "Bookmark",
            SchedEditorField::Vfo => "VFO",
            SchedEditorField::Center => "Center",
            SchedEditorField::CenterAt => "  at",
            SchedEditorField::CenterTools => "",
            SchedEditorField::Group => "Group",
            SchedEditorField::Start if local => "Start loc",
            SchedEditorField::Start => "Start UTC",
            SchedEditorField::End if local => "End local",
            SchedEditorField::End => "End UTC",
            SchedEditorField::Days => "Days",
            SchedEditorField::Repeat => "Repeat",
            SchedEditorField::TuneOnly => "Action",
            SchedEditorField::TurnOff
            | SchedEditorField::Record
            | SchedEditorField::RecNative
            | SchedEditorField::RecBaseband => "",
            SchedEditorField::RecDir => "Folder",
            SchedEditorField::Mute => "Mute",
            SchedEditorField::Then => "Then",
            SchedEditorField::Buttons => "",
        }
    }

    fn is_text(self) -> bool {
        matches!(
            self,
            SchedEditorField::Start | SchedEditorField::End | SchedEditorField::CenterAt
        )
    }
}

/// The buttons beside the center (spec 37.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CenterTool {
    /// A center that fits this job and the overlapping ones.
    Fit,
    /// Back to the bookmark's frequency (empties the field).
    Bookmark,
}

impl CenterTool {
    pub const ALL: [CenterTool; 2] = [CenterTool::Fit, CenterTool::Bookmark];

    pub fn label(self) -> &'static str {
        match self {
            CenterTool::Fit => "[Fit]",
            CenterTool::Bookmark => "[Bookmark]",
        }
    }
}

/// `8 650 000`: Hz in groups of three.
pub fn hz_grouped(hz: u64) -> String {
    let d = hz.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// What an input did to the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedEditorOutcome {
    Open,
    /// Validate with `build()` and save.
    Apply,
    Cancel,
    /// Open the bookmark picker.
    PickBookmark,
    /// Open the "Then" picker.
    PickThen,
    /// Open the VFO picker.
    PickVfo,
    /// Fill the center with one that fits (the app computes it).
    Fit,
    /// Open the group picker.
    PickGroup,
    /// Ask for the job's recordings folder (a prompt with `[Browse…]`).
    PickFolder,
    /// Save the job and make a group of it (`[Convert to group]`, spec 64).
    ToGroup,
}

/// The job editor form.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduleEditor {
    /// The edited job's index, or `None` when adding.
    pub original: Option<usize>,
    pub title: String,
    /// The chosen bookmark (required).
    pub bookmark: Option<BookmarkRef>,
    pub tuning: Tuning,
    pub start: TextInput,
    pub end: TextInput,
    /// Weekdays in the displayed clock (index 0 = Sunday).
    pub days: [bool; 7],
    pub day_cursor: usize,
    pub repeat: Repeat,
    pub action: JobAction,
    /// The outputs a Record job records (kept while Tune only is chosen).
    pub record_native: bool,
    pub record_baseband: bool,
    pub mute: bool,
    /// The job's recordings folder (empty: the VFO's, spec 57; kept while
    /// Tune only is chosen, not saved then).
    pub rec_dir: String,
    /// The folder used when `rec_dir` is empty (the job's type's), shown.
    pub default_rec_dir: String,
    /// What a Record job tunes to when it ends (kept while Tune only is
    /// chosen, not saved then).
    pub after: After,
    /// The jobs "Then" may name: (id, "1400 DSC 4"), the list's others.
    pub after_jobs: Vec<(u64, String)>,
    /// The VFO it runs on and its center rule (1.0.0, spec 37.7; a new
    /// job takes the active VFO).
    pub vfo: String,
    pub center: bool,
    /// The fixed center in Hz (empty: the bookmark's frequency).
    pub center_at: TextInput,
    pub center_tool: CenterTool,
    /// The VFOs it may run on, in panel order: (name, type).
    pub vfos: Vec<(String, String)>,
    /// The group it belongs to (spec 64).
    pub group: Option<u64>,
    /// The groups of the list.
    pub groups: Vec<Group>,
    /// Displayed clock's offset from UTC in minutes (0 = UTC).
    pub offset_min: i32,
    /// Whether times are shown in local time.
    pub local: bool,
    /// Carried over from the edited job.
    enabled: bool,
    field: SchedEditorField,
    editing: bool,
    button: EditorButton,
    backup: Option<TextInput>,
    pub error: Option<String>,
}

impl ScheduleEditor {
    /// A form for a new job. `offset_min` is the local clock's offset when
    /// `local` is set (ignored otherwise).
    pub fn new_add(local: bool, offset_min: i32) -> Self {
        let mut e = Self {
            original: None,
            title: "Add scheduled job".to_string(),
            bookmark: None,
            tuning: Tuning::default(),
            start: TextInput::digits("0000", 4),
            end: TextInput::digits("0000", 4),
            days: [true; 7],
            day_cursor: 0,
            repeat: Repeat::Weekly,
            action: JobAction::Record,
            record_native: true,
            record_baseband: false,
            mute: false,
            rec_dir: String::new(),
            default_rec_dir: String::new(),
            after: After::None,
            after_jobs: Vec::new(),
            vfo: super::job::MASTER.to_string(),
            center: true,
            center_at: TextInput::digits("", 10),
            center_tool: CenterTool::Fit,
            vfos: Vec::new(),
            group: None,
            groups: Vec::new(),
            offset_min: if local { offset_min } else { 0 },
            local,
            enabled: true,
            field: SchedEditorField::Bookmark,
            editing: false,
            button: EditorButton::Apply,
            backup: None,
            error: None,
        };
        e.set_window(Window::default());
        e
    }

    /// A form over job `idx`.
    pub fn new_edit(idx: usize, job: &Job, local: bool, offset_min: i32) -> Self {
        let mut e = Self::new_add(local, offset_min);
        e.original = Some(idx);
        e.title = "Edit scheduled job".to_string();
        e.bookmark = (!job.turns_off()).then(|| job.bookmark.clone());
        e.tuning = job.tuning.clone();
        e.repeat = job.repeat;
        e.action = job.action;
        e.record_native = job.record_native;
        e.record_baseband = job.record_baseband;
        e.mute = job.mute;
        e.rec_dir = job.rec_dir.clone();
        e.after = job.after;
        e.vfo = job.vfo.clone();
        e.center = job.center;
        e.set_center_hz(job.center_hz);
        e.enabled = job.enabled;
        e.group = job.group;
        e.set_window(job.window);
        if !e.is_enabled(e.field) {
            e.field = SchedEditorField::Vfo;
        }
        e
    }

    /// The fixed center typed (None: empty, the bookmark's frequency).
    pub fn center_hz(&self) -> Option<u64> {
        self.center_at.text().parse::<u64>().ok().filter(|h| *h > 0)
    }

    pub fn set_center_hz(&mut self, hz: Option<u64>) {
        self.center_at
            .set(hz.map_or(String::new(), |h| h.to_string()));
    }

    /// `2 DSC 8M`: the chosen VFO with its number (`DSC 8M (gone)` when it
    /// does not exist).
    pub fn vfo_label(&self) -> String {
        if self.vfo == OWN {
            return OWN.to_string();
        }
        match self.vfos.iter().position(|(n, _)| *n == self.vfo) {
            Some(i) => format!("{} {}", i + 1, self.vfo),
            None if self.vfos.is_empty() => self.vfo.clone(),
            None => format!("{} (gone)", self.vfo),
        }
    }

    /// The VFO choices: the VFOs, then `(own)` for a Record job (spec
    /// 37.7).
    pub fn vfo_options(&self) -> Vec<String> {
        let mut v: Vec<String> = self.vfos.iter().map(|(n, _)| n.clone()).collect();
        if self.action == JobAction::Record && !v.is_empty() {
            v.push(OWN.to_string());
        }
        v
    }

    /// Left/Right on VFO: the previous / next VFO.
    fn cycle_vfo(&mut self, dir: i32) {
        let opts = self.vfo_options();
        let n = opts.len() as i32;
        if n == 0 {
            return;
        }
        let i = opts
            .iter()
            .position(|v| *v == self.vfo)
            .map_or(if dir > 0 { -1 } else { 0 }, |i| i as i32);
        self.vfo = opts[(i + dir).rem_euclid(n) as usize].clone();
    }

    /// Choose option `i` of [`Self::vfo_options`] (the picker).
    pub fn set_vfo_index(&mut self, i: usize) {
        if let Some(n) = self.vfo_options().get(i) {
            self.vfo = n.clone();
        }
    }

    /// The chosen group, if it is still in the list.
    pub fn group_def(&self) -> Option<&Group> {
        let id = self.group?;
        self.groups.iter().find(|g| g.id == id)
    }

    /// The Group choices: none, then the list's groups.
    pub fn group_options(&self) -> Vec<Option<u64>> {
        let mut v = vec![None];
        v.extend(self.groups.iter().map(|g| Some(g.id)));
        v
    }

    /// Put the job in group `g` (None: out of its group, which fills the
    /// times, the repeat and a Record job's Then with the group's).
    pub fn set_group(&mut self, g: Option<u64>) {
        if g == self.group {
            return;
        }
        if g.is_none()
            && let Some(old) = self.group_def().cloned()
        {
            self.set_window(old.window);
            self.repeat = old.repeat;
            self.after = old.after;
        }
        self.group = g;
        if !self.is_enabled(self.field) {
            self.field = SchedEditorField::Group;
        }
        self.error = None;
    }

    /// Choose option `i` of [`Self::group_options`] (the picker); the one
    /// after them is "Convert to a new group" when [`Self::can_convert`].
    pub fn set_group_index(&mut self, i: usize) -> SchedEditorOutcome {
        let opts = self.group_options();
        match opts.get(i) {
            Some(g) => self.set_group(*g),
            None if i == opts.len() && self.can_convert() => return self.convert(),
            None => {}
        }
        SchedEditorOutcome::Open
    }

    /// Whether `[Convert to group]` is offered: the job is in no group.
    pub fn can_convert(&self) -> bool {
        self.group.is_none()
    }

    /// `[Convert to group]`: the app saves the job and makes a group of it.
    pub fn convert(&mut self) -> SchedEditorOutcome {
        if !self.can_convert() {
            return SchedEditorOutcome::Open;
        }
        self.finish_edit();
        self.field = SchedEditorField::Group;
        SchedEditorOutcome::ToGroup
    }

    fn cycle_group(&mut self, dir: i32) {
        let opts = self.group_options();
        let i = opts.iter().position(|g| *g == self.group).unwrap_or(0) as i32;
        self.set_group(opts[(i + dir).rem_euclid(opts.len() as i32) as usize]);
    }

    /// The name of option `g` ("(none)" for no group).
    pub fn group_option_label(&self, g: Option<u64>) -> String {
        match g {
            None => "(none)".to_string(),
            Some(id) => self
                .groups
                .iter()
                .find(|x| x.id == id)
                .map_or("(group gone)".to_string(), |x| x.name.clone()),
        }
    }

    /// What a field the group decides shows (`0600 (group)`), None when
    /// the job has no group or `f` is not such a field.
    pub fn group_note(&self, f: SchedEditorField) -> Option<String> {
        let g = self.group_def()?;
        let w = g.window.shifted(self.offset_min);
        Some(match f {
            SchedEditorField::Start => format!("{:04} (the group's)", w.start),
            SchedEditorField::End if g.has_end => format!("{:04} (the group's)", w.end),
            SchedEditorField::End => "none (the group's)".to_string(),
            SchedEditorField::Days => match w.days_label() {
                d if d.is_empty() => "every day (the group's)".to_string(),
                d => format!("{d} (the group's)"),
            },
            SchedEditorField::Repeat => format!("{} (the group's)", g.repeat.label()),
            SchedEditorField::Then => format!("the group's: {}", self.after_option_label(g.after)),
            _ => return None,
        })
    }

    /// Fill Start/End/Days from a UTC window, in the displayed clock.
    fn set_window(&mut self, utc: Window) {
        let w = utc.shifted(self.offset_min);
        self.start.set(format!("{:04}", w.start));
        self.end.set(format!("{:04}", w.end));
        self.days = w.days;
    }

    /// Choose `b` (in list `list`): its name and tuning fill the form. When
    /// adding, so does its schedule (which may then be overridden); when
    /// editing, the job keeps its times and days (the bookmark may be changed
    /// on purpose without the time).
    pub fn set_bookmark(&mut self, list: &str, b: &Bookmark) {
        self.bookmark = Some(BookmarkRef {
            list: list.to_string(),
            name: b.name.clone(),
        });
        self.tuning = Tuning::of(b);
        if self.native_locked() {
            self.record_native = true;
        }
        if self.original.is_none() {
            self.set_window(Window::new(b.start_utc, b.end_utc, b.days));
        }
        self.error = None;
    }

    pub fn field(&self) -> SchedEditorField {
        self.field
    }

    /// Whether the job's type always records its native output (DSC), so
    /// its Native check is on and locked (spec 14.7).
    pub fn native_locked(&self) -> bool {
        crate::vfo::types::lookup(&self.tuning.vfo_type).is_some_and(|t| t.native_always_on())
    }

    pub fn is_editing(&self) -> bool {
        self.editing
    }

    pub fn button(&self) -> EditorButton {
        self.button
    }

    pub fn text(&self, f: SchedEditorField) -> Option<&TextInput> {
        match f {
            SchedEditorField::Start => Some(&self.start),
            SchedEditorField::End => Some(&self.end),
            SchedEditorField::CenterAt => Some(&self.center_at),
            _ => None,
        }
    }

    fn text_mut(&mut self, f: SchedEditorField) -> Option<&mut TextInput> {
        match f {
            SchedEditorField::Start => Some(&mut self.start),
            SchedEditorField::End => Some(&mut self.end),
            SchedEditorField::CenterAt => Some(&mut self.center_at),
            _ => None,
        }
    }

    pub fn day_labels(&self) -> [(&'static str, bool); 7] {
        std::array::from_fn(|i| (DAY_LABELS[i], self.days[i]))
    }

    // ── Navigation ───────────────────────────────────────────────────────

    /// Whether field `f` can be used: a "Tune only" job has no end (it
    /// only tunes at its start) and so nothing to mute.
    pub fn is_enabled(&self, f: SchedEditorField) -> bool {
        if !self.center
            && matches!(
                f,
                SchedEditorField::CenterAt | SchedEditorField::CenterTools
            )
        {
            return false;
        }
        if self.vfo == OWN && f == SchedEditorField::Then {
            return false;
        }
        // In a group: its times, repeat and Then (spec 64).
        if self.group.is_some()
            && matches!(
                f,
                SchedEditorField::Start
                    | SchedEditorField::End
                    | SchedEditorField::Days
                    | SchedEditorField::Repeat
                    | SchedEditorField::Then
            )
        {
            return false;
        }
        if self.action == JobAction::Off
            && matches!(
                f,
                SchedEditorField::Bookmark
                    | SchedEditorField::Center
                    | SchedEditorField::CenterAt
                    | SchedEditorField::CenterTools
            )
        {
            return false;
        }
        !(self.action != JobAction::Record
            && matches!(
                f,
                SchedEditorField::End
                    | SchedEditorField::Mute
                    | SchedEditorField::RecNative
                    | SchedEditorField::RecBaseband
                    | SchedEditorField::RecDir
                    | SchedEditorField::Then
            ))
    }

    /// Move to the next usable field in direction `dir`.
    fn step_field(&mut self, dir: i32) {
        let all = SchedEditorField::ALL;
        let n = all.len() as i32;
        let mut i = all.iter().position(|f| *f == self.field).unwrap_or(0) as i32;
        loop {
            i = (i + dir).rem_euclid(n);
            if self.is_enabled(all[i as usize]) {
                break;
            }
        }
        self.field = all[i as usize];
    }

    fn finish_edit(&mut self) {
        self.editing = false;
        self.backup = None;
    }

    /// Select `f` (a click), committing an edit of another field. A
    /// disabled field is not selected.
    pub fn select_field(&mut self, f: SchedEditorField) {
        if !self.is_enabled(f) {
            return;
        }
        if f != self.field {
            self.finish_edit();
        }
        self.field = f;
    }

    pub fn up(&mut self) {
        self.finish_edit();
        self.step_field(-1);
    }

    pub fn down(&mut self) {
        self.finish_edit();
        self.step_field(1);
    }

    pub fn tab(&mut self, forward: bool) {
        self.finish_edit();
        self.step_field(if forward { 1 } else { -1 });
    }

    /// Left/Right: move the text cursor while editing, else change the value.
    pub fn horizontal(&mut self, dir: i32) {
        if self.editing {
            let f = self.field;
            if let Some(t) = self.text_mut(f) {
                if dir < 0 { t.left() } else { t.right() }
            }
            return;
        }
        match self.field {
            SchedEditorField::Days => {
                self.day_cursor = (self.day_cursor as i32 + dir).rem_euclid(7) as usize
            }
            SchedEditorField::Repeat => self.repeat = self.repeat.toggled(),
            f @ (SchedEditorField::TuneOnly
            | SchedEditorField::TurnOff
            | SchedEditorField::Record
            | SchedEditorField::RecNative
            | SchedEditorField::RecBaseband
            | SchedEditorField::Mute
            | SchedEditorField::Center) => self.activate(f),
            SchedEditorField::Then => self.cycle_after(dir),
            SchedEditorField::Vfo => self.cycle_vfo(dir),
            SchedEditorField::Group => self.cycle_group(dir),
            SchedEditorField::CenterTools => {
                self.center_tool = match self.center_tool {
                    CenterTool::Fit => CenterTool::Bookmark,
                    CenterTool::Bookmark => CenterTool::Fit,
                }
            }
            SchedEditorField::Buttons => {
                self.button = if self.button == EditorButton::Apply {
                    EditorButton::Cancel
                } else {
                    EditorButton::Apply
                }
            }
            _ => {}
        }
    }

    /// Choose a radio row or flip a checkbox.
    pub fn activate(&mut self, f: SchedEditorField) {
        if !self.is_enabled(f) {
            return;
        }
        match f {
            SchedEditorField::TuneOnly => self.action = JobAction::Tune,
            SchedEditorField::TurnOff => self.action = JobAction::Off,
            SchedEditorField::Record => self.action = JobAction::Record,
            SchedEditorField::RecNative if self.native_locked() => self.record_native = true,
            SchedEditorField::RecNative => self.record_native = !self.record_native,
            SchedEditorField::RecBaseband => self.record_baseband = !self.record_baseband,
            SchedEditorField::Mute => self.mute = !self.mute,
            SchedEditorField::Center => self.center = !self.center,
            _ => {}
        }
    }

    /// The text of a radio / checkbox row.
    pub fn choice_label(&self, f: SchedEditorField) -> String {
        let radio = |on: bool| if on { "(•)" } else { "( )" };
        let check = |on: bool| if on { "[x]" } else { "[ ]" };
        match f {
            SchedEditorField::TuneOnly => {
                format!("{} Tune only", radio(self.action == JobAction::Tune))
            }
            SchedEditorField::TurnOff => {
                format!("{} Turn VFO off", radio(self.action == JobAction::Off))
            }
            SchedEditorField::Record => {
                format!("{} Record", radio(self.action == JobAction::Record))
            }
            SchedEditorField::RecNative if self.native_locked() => "    [x] Native (always)".into(),
            SchedEditorField::RecNative => format!("    {} Native", check(self.record_native)),
            SchedEditorField::RecBaseband => {
                format!("    {} Baseband", check(self.record_baseband))
            }
            SchedEditorField::Mute => format!("{} while it runs", check(self.mute)),
            SchedEditorField::RecDir if self.rec_dir.is_empty() => {
                format!("the VFO's: {} [..]", self.default_rec_dir)
            }
            SchedEditorField::RecDir => format!("{} [..]", self.rec_dir),
            SchedEditorField::Then if self.vfo == OWN && self.action == JobAction::Record => {
                "own VFO: it goes when the job ends".into()
            }
            SchedEditorField::Then => format!("◂ {} ▸", self.after_label()),
            SchedEditorField::Vfo => format!("◂ {} ▸", self.vfo_label()),
            SchedEditorField::Group => format!("◂ {} ▸", self.group_option_label(self.group)),
            SchedEditorField::Center if self.center => "[x] set when it starts".into(),
            SchedEditorField::Center => "[ ] keep (moves only if it does not fit)".into(),
            _ => String::new(),
        }
    }

    /// The "Then" choices in order: None, Previous Tune, the list's jobs.
    pub fn after_options(&self) -> Vec<After> {
        let mut v = vec![After::None, After::PrevTune];
        v.extend(self.after_jobs.iter().map(|(id, _)| After::Job(*id)));
        v
    }

    /// The text of a "Then" choice ("↴ 1400 DSC 4").
    pub fn after_option_label(&self, a: After) -> String {
        match a {
            After::None => "None: stay".to_string(),
            After::PrevTune => "▲ Previous Tune".to_string(),
            After::Job(id) => match self.after_jobs.iter().find(|(i, _)| *i == id) {
                Some((_, l)) => format!("↴ {l}"),
                None => "↴ (job gone)".to_string(),
            },
        }
    }

    pub fn after_label(&self) -> String {
        self.after_option_label(self.after)
    }

    /// Choose option `i` of [`Self::after_options`] (the picker).
    pub fn set_after_index(&mut self, i: usize) {
        if let Some(a) = self.after_options().get(i) {
            self.after = *a;
        }
    }

    /// Left/Right on "Then": the previous / next choice.
    fn cycle_after(&mut self, dir: i32) {
        let opts = self.after_options();
        let i = opts.iter().position(|a| *a == self.after).unwrap_or(0) as i32;
        self.after = opts[(i + dir).rem_euclid(opts.len() as i32) as usize];
    }

    pub fn toggle_day(&mut self, i: usize) {
        if i < 7 {
            self.finish_edit();
            self.field = SchedEditorField::Days;
            self.day_cursor = i;
            self.days[i] = !self.days[i];
        }
    }

    /// ENTER.
    pub fn enter(&mut self) -> SchedEditorOutcome {
        if self.editing {
            self.finish_edit();
            self.step_field(1);
            return SchedEditorOutcome::Open;
        }
        match self.field {
            SchedEditorField::Bookmark => return SchedEditorOutcome::PickBookmark,
            SchedEditorField::Then => return SchedEditorOutcome::PickThen,
            SchedEditorField::Vfo => return SchedEditorOutcome::PickVfo,
            SchedEditorField::Group => return SchedEditorOutcome::PickGroup,
            SchedEditorField::RecDir => return SchedEditorOutcome::PickFolder,
            SchedEditorField::CenterTools => return self.press_center(self.center_tool),
            SchedEditorField::Days => self.days[self.day_cursor] = !self.days[self.day_cursor],
            SchedEditorField::Repeat => self.repeat = self.repeat.toggled(),
            f @ (SchedEditorField::TuneOnly
            | SchedEditorField::TurnOff
            | SchedEditorField::Record
            | SchedEditorField::RecNative
            | SchedEditorField::RecBaseband
            | SchedEditorField::Mute
            | SchedEditorField::Center) => self.activate(f),
            SchedEditorField::Buttons => return self.press(self.button),
            f => self.begin_text_edit(f),
        }
        SchedEditorOutcome::Open
    }

    pub fn begin_text_edit(&mut self, f: SchedEditorField) {
        if !self.is_enabled(f) {
            return;
        }
        self.select_field(f);
        if let Some(t) = self.text_mut(f) {
            t.select_all();
            let snapshot = t.clone();
            self.backup = Some(snapshot);
            self.editing = true;
        }
    }

    /// `[Fit]` (the app fills the center) or `[Bookmark]` (empties it).
    pub fn press_center(&mut self, t: CenterTool) -> SchedEditorOutcome {
        if !self.center {
            return SchedEditorOutcome::Open;
        }
        self.finish_edit();
        self.field = SchedEditorField::CenterTools;
        self.center_tool = t;
        match t {
            CenterTool::Fit => SchedEditorOutcome::Fit,
            CenterTool::Bookmark => {
                self.center_at.set("");
                self.error = None;
                SchedEditorOutcome::Open
            }
        }
    }

    pub fn press(&mut self, b: EditorButton) -> SchedEditorOutcome {
        self.finish_edit();
        self.field = SchedEditorField::Buttons;
        self.button = b;
        match b {
            EditorButton::Apply => SchedEditorOutcome::Apply,
            EditorButton::Cancel => SchedEditorOutcome::Cancel,
        }
    }

    /// Esc: revert the field being edited, or cancel the form.
    pub fn escape(&mut self) -> SchedEditorOutcome {
        if !self.editing {
            return SchedEditorOutcome::Cancel;
        }
        self.editing = false;
        if let Some(b) = self.backup.take() {
            let f = self.field;
            if let Some(t) = self.text_mut(f) {
                *t = b;
            }
        }
        SchedEditorOutcome::Open
    }

    // ── Typing ───────────────────────────────────────────────────────────

    /// A printable character: typed into a time ("type to edit" on a
    /// selected time field); Space toggles the weekday under the cursor.
    pub fn type_char(&mut self, c: char) {
        if !self.editing {
            match self.field {
                f if f.is_text() => self.begin_text_edit(f),
                SchedEditorField::Days if c == ' ' => {
                    self.days[self.day_cursor] = !self.days[self.day_cursor];
                    return;
                }
                _ => return,
            }
        }
        let f = self.field;
        if let Some(t) = self.text_mut(f) {
            t.insert(c);
        }
    }

    pub fn backspace(&mut self) {
        let f = self.field;
        if self.editing
            && let Some(t) = self.text_mut(f)
        {
            t.backspace();
        }
    }

    pub fn delete(&mut self) {
        let f = self.field;
        if self.editing
            && let Some(t) = self.text_mut(f)
        {
            t.delete();
        }
    }

    pub fn home(&mut self) {
        let f = self.field;
        if self.editing
            && let Some(t) = self.text_mut(f)
        {
            t.home();
        }
    }

    pub fn end_key(&mut self) {
        let f = self.field;
        if self.editing
            && let Some(t) = self.text_mut(f)
        {
            t.end();
        }
    }

    // ── Result ───────────────────────────────────────────────────────────

    /// Validate and build the job (id 0: the module assigns or keeps it),
    /// with its window converted back to UTC.
    pub fn build(&self) -> Result<Job, String> {
        let off = self.action == JobAction::Off;
        // A Turn off job keeps no bookmark (the form keeps the one chosen).
        let bookmark = match &self.bookmark {
            _ if off => BookmarkRef::default(),
            Some(b) => b.clone(),
            None => return Err("Choose a bookmark".into()),
        };
        let time = |t: &TextInput, what: &str| -> Result<u16, String> {
            t.text()
                .parse::<u16>()
                .ok()
                .filter(|v| time_valid(*v))
                .ok_or(format!("{what} must be a time HHMM (0000..2359)"))
        };
        // A "Tune only" or "Turn VFO off" job has no end: it is kept as its
        // start minute.
        let tune = self.action != JobAction::Record;
        // In a group: the group's times (spec 64).
        let group = match self.group {
            Some(_) => {
                let g = self
                    .group_def()
                    .ok_or("Its group is gone: choose another or none")?;
                if !tune && !g.has_end {
                    return Err(format!(
                        "Group \"{}\" has no End: a Record job needs one",
                        g.name
                    ));
                }
                Some(g)
            }
            None => None,
        };
        let start = match group {
            Some(g) => g.window.shifted(self.offset_min).start,
            None => time(&self.start, "Start")?,
        };
        let end = if let Some(g) = group {
            g.window.shifted(self.offset_min).end
        } else if tune {
            Window::new(start, start, self.days).first_minute().end
        } else {
            time(&self.end, "End")?
        };
        if start == end && start != 0 {
            return Err("Start and end must differ (0000-0000 = all day)".into());
        }
        if group.is_none() && !self.days.iter().any(|d| *d) {
            return Err("Check at least one day".into());
        }
        let record_native = self.record_native || self.native_locked();
        if !tune && !record_native && !self.record_baseband {
            return Err("Choose Native or Baseband to record".into());
        }
        let own = self.vfo == OWN;
        if own && tune {
            return Err(format!("{OWN} is for Record jobs: choose a VFO"));
        }
        if !own && !self.vfos.is_empty() && !self.vfos.iter().any(|(n, _)| *n == self.vfo) {
            return Err(format!("VFO {} is gone: choose a VFO", self.vfo));
        }
        let shown = Window::new(start, end, self.days);
        let mut job = Job {
            id: 0,
            enabled: self.enabled,
            bookmark,
            tuning: if off {
                Tuning::default()
            } else {
                self.tuning.clone()
            },
            window: shown.shifted(-self.offset_min),
            repeat: self.repeat,
            action: self.action,
            record_native,
            record_baseband: self.record_baseband,
            rec_type: None,
            mute: self.mute && !tune,
            rec_dir: if tune {
                String::new()
            } else {
                self.rec_dir.trim().to_string()
            },
            after: if tune || own { After::None } else { self.after },
            vfo: self.vfo.clone(),
            center: self.center || off,
            center_hz: self.center_hz().filter(|_| self.center && !off),
            group: None,
        };
        if let Some(g) = group {
            g.mirror(&mut job);
        }
        Ok(job)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vfo::model::Mode;

    fn navtex() -> Bookmark {
        Bookmark {
            name: "NAVTEX".into(),
            frequency_hz: 518_000,
            start_utc: 2300,
            end_utc: 2330,
            days: [false, true, false, false, false, false, false], // Monday
            settings: crate::bookmarks::model::voice_part(Mode::Usb, None, None),
            ..Bookmark::default()
        }
    }

    fn type_str(e: &mut ScheduleEditor, s: &str) {
        for c in s.chars() {
            e.type_char(c);
        }
    }

    #[test]
    fn the_vfo_and_center_rows() {
        let mut e = ScheduleEditor::new_add(false, 0);
        e.set_bookmark("Ships", &navtex());
        e.vfos = vec![
            ("Master".into(), "Voice".into()),
            ("DSC 8M".into(), "DSC".into()),
        ];
        e.select_field(SchedEditorField::Vfo);
        assert_eq!(e.choice_label(SchedEditorField::Vfo), "◂ 1 Master ▸");
        e.horizontal(1);
        assert_eq!(e.choice_label(SchedEditorField::Vfo), "◂ 2 DSC 8M ▸");
        e.horizontal(1);
        assert_eq!(e.choice_label(SchedEditorField::Vfo), "◂ (own) ▸");
        e.select_field(SchedEditorField::Then);
        assert!(
            !e.is_enabled(SchedEditorField::Then),
            "no Then on its own VFO"
        );
        assert_eq!(
            e.choice_label(SchedEditorField::Then),
            "own VFO: it goes when the job ends"
        );
        assert_eq!(e.build().unwrap().vfo, OWN);
        e.action = JobAction::Tune;
        assert_eq!(
            e.build().unwrap_err(),
            "(own) is for Record jobs: choose a VFO"
        );
        assert_eq!(e.vfo_options().len(), 2, "not offered to Tune only");
        e.action = JobAction::Record;
        e.select_field(SchedEditorField::Vfo);
        e.horizontal(1);
        assert_eq!(e.vfo, "Master", "wraps");
        assert_eq!(e.enter(), SchedEditorOutcome::PickVfo);
        e.set_vfo_index(1);
        // the fixed center: typed, then back to the bookmark
        e.down();
        e.down();
        assert_eq!(e.field(), SchedEditorField::CenterAt);
        type_str(&mut e, "8650000");
        e.enter();
        assert_eq!(e.field(), SchedEditorField::CenterTools);
        let j = e.build().unwrap();
        assert_eq!(
            (j.vfo.as_str(), j.center, j.center_hz),
            ("DSC 8M", true, Some(8_650_000))
        );
        assert_eq!(e.enter(), SchedEditorOutcome::Fit, "[Fit] is the app's");
        e.horizontal(1);
        assert_eq!(e.enter(), SchedEditorOutcome::Open);
        assert_eq!(e.build().unwrap().center_hz, None, "[Bookmark] empties it");
        // unchecked: the field and the buttons are skipped
        e.set_center_hz(Some(9_000_000));
        e.select_field(SchedEditorField::Center);
        e.enter();
        assert!(!e.is_enabled(SchedEditorField::CenterAt));
        e.down();
        assert_eq!(e.field(), SchedEditorField::Group);
        e.down();
        assert_eq!(e.field(), SchedEditorField::Start);
        let j = e.build().unwrap();
        assert_eq!((j.center, j.center_hz), (false, None), "keep has no center");
        // a gone VFO is refused
        e.vfo = "Gone".into();
        assert_eq!(e.choice_label(SchedEditorField::Vfo), "◂ Gone (gone) ▸");
        assert_eq!(e.build().unwrap_err(), "VFO Gone is gone: choose a VFO");
        assert_eq!(hz_grouped(8_650_000), "8 650 000");
        assert_eq!(hz_grouped(518_000), "518 000");
    }

    #[test]
    fn a_bookmark_is_required() {
        let e = ScheduleEditor::new_add(false, 0);
        assert_eq!(e.build().unwrap_err(), "Choose a bookmark");
        assert_eq!(e.clone().enter(), SchedEditorOutcome::PickBookmark);
    }

    #[test]
    fn choosing_a_bookmark_fills_the_schedule_and_tuning() {
        let mut e = ScheduleEditor::new_add(false, 0);
        e.set_bookmark("Ships", &navtex());
        assert_eq!((e.start.text(), e.end.text()), ("2300", "2330"));
        assert_eq!(e.days, navtex().days);
        let j = e.build().unwrap();
        assert_eq!(j.name(), "NAVTEX");
        assert_eq!(j.bookmark.list, "Ships");
        assert_eq!(j.tuning.frequency_hz, 518_000);
        assert_eq!(j.window, Window::new(2300, 2330, navtex().days));
        assert!(j.enabled);
    }

    #[test]
    fn changing_the_bookmark_of_an_edited_job_keeps_its_times_and_days() {
        let mut add = ScheduleEditor::new_add(false, 0);
        add.set_bookmark("Ships", &navtex());
        let mut job = add.build().unwrap();
        job.window = Window::new(600, 630, [false, true, false, false, false, false, false]);
        let mut e = ScheduleEditor::new_edit(0, &job, false, 0);
        let other = Bookmark {
            name: "Unscheduled".into(),
            frequency_hz: 2_187_500,
            ..Bookmark::default()
        };
        e.set_bookmark("General", &other);
        assert_eq!(
            (e.start.text(), e.end.text()),
            ("0600", "0630"),
            "times kept"
        );
        assert_eq!(e.days, job.window.days, "days kept");
        let j = e.build().unwrap();
        assert_eq!(j.name(), "Unscheduled");
        assert_eq!(
            j.tuning.frequency_hz, 2_187_500,
            "the tuning follows the bookmark"
        );
        assert_eq!(j.window, job.window);
    }

    #[test]
    fn the_bookmark_schedule_can_be_overridden() {
        let mut e = ScheduleEditor::new_add(false, 0);
        e.set_bookmark("Ships", &navtex());
        e.select_field(SchedEditorField::Start);
        type_str(&mut e, "0600"); // type-to-edit replaces the selection
        e.enter();
        assert_eq!(e.field(), SchedEditorField::End);
        type_str(&mut e, "0630");
        e.enter();
        e.toggle_day(3); // add Wednesday
        let j = e.build().unwrap();
        assert_eq!(j.window.start, 600);
        assert_eq!(j.window.end, 630);
        assert!(j.window.days[1] && j.window.days[3]);
    }

    #[test]
    fn local_time_is_shown_and_typed_but_stored_in_utc() {
        // UTC+2: the bookmark's Monday 23:00 UTC shows as Tuesday 01:00.
        let mut e = ScheduleEditor::new_add(true, 120);
        e.set_bookmark("Ships", &navtex());
        assert_eq!((e.start.text(), e.end.text()), ("0100", "0130"));
        assert!(e.days[2] && !e.days[1], "Tuesday locally");
        assert_eq!(SchedEditorField::Start.label(true), "Start loc");
        let j = e.build().unwrap();
        assert_eq!(j.window, Window::new(2300, 2330, navtex().days));
        // Editing shows the stored UTC job in local time again.
        let back = ScheduleEditor::new_edit(0, &j, true, 120);
        assert_eq!(back.start.text(), "0100");
        assert_eq!(back.build().unwrap().window, j.window);
    }

    #[test]
    fn validation_errors() {
        let mut e = ScheduleEditor::new_add(false, 0);
        e.set_bookmark("Ships", &navtex());
        e.start.set("2460");
        assert!(e.build().unwrap_err().starts_with("Start must be"));
        e.start.set("0600");
        e.end.set("0600");
        assert!(
            e.build()
                .unwrap_err()
                .starts_with("Start and end must differ")
        );
        e.start.set("0000");
        e.end.set("0000");
        assert!(e.build().is_ok(), "0000-0000 = all day");
        e.days = [false; 7];
        assert_eq!(e.build().unwrap_err(), "Check at least one day");
    }

    #[test]
    fn action_is_tune_only_or_record_with_native_and_baseband_checks() {
        let mut e = ScheduleEditor::new_add(false, 0);
        e.set_bookmark("Ships", &navtex());
        assert_eq!(e.choice_label(SchedEditorField::TuneOnly), "( ) Tune only");
        assert_eq!(e.choice_label(SchedEditorField::Record), "(•) Record");
        assert_eq!(
            e.choice_label(SchedEditorField::RecNative),
            "    [x] Native"
        );
        assert_eq!(
            e.choice_label(SchedEditorField::RecBaseband),
            "    [ ] Baseband"
        );
        e.select_field(SchedEditorField::RecBaseband);
        e.enter();
        let j = e.build().unwrap();
        assert!(j.record_native && j.record_baseband, "both");
        e.horizontal(1);
        e.select_field(SchedEditorField::RecNative);
        e.enter();
        assert_eq!(
            e.build().unwrap_err(),
            "Choose Native or Baseband to record"
        );
        e.select_field(SchedEditorField::TuneOnly);
        e.enter();
        let j = e.build().unwrap();
        assert_eq!(j.action, JobAction::Tune, "Tune needs no output");
        e.select_field(SchedEditorField::Repeat);
        e.enter();
        assert_eq!(e.repeat, Repeat::Once);
        let back = ScheduleEditor::new_edit(0, &j, false, 0);
        assert_eq!(back.action, JobAction::Tune);
    }

    #[test]
    fn a_record_jobs_folder_round_trips_and_tune_only_has_none() {
        let mut e = ScheduleEditor::new_add(false, 0);
        e.set_bookmark("Ships", &navtex());
        e.select_field(SchedEditorField::RecDir);
        assert_eq!(e.enter(), SchedEditorOutcome::PickFolder);
        e.rec_dir = "~/jobs".into();
        assert_eq!(e.choice_label(SchedEditorField::RecDir), "~/jobs [..]");
        let job = e.build().unwrap();
        assert_eq!(job.rec_dir, "~/jobs");
        let back = ScheduleEditor::new_edit(0, &job, false, 0);
        assert_eq!(back.rec_dir, "~/jobs");
        // Tune only: no folder (the row is skipped)
        e.activate(SchedEditorField::TuneOnly);
        assert!(!e.is_enabled(SchedEditorField::RecDir));
        assert_eq!(e.build().unwrap().rec_dir, "");
    }

    #[test]
    fn mute_is_a_checkbox_and_round_trips_through_edit() {
        let mut e = ScheduleEditor::new_add(false, 0);
        e.set_bookmark("Ships", &navtex());
        e.select_field(SchedEditorField::Mute);
        assert!(!e.mute);
        e.enter();
        assert!(e.mute);
        e.horizontal(1);
        assert!(!e.mute, "Left/Right toggle it too");
        e.enter();
        let j = e.build().unwrap();
        assert!(j.mute);
        let back = ScheduleEditor::new_edit(0, &j, false, 0);
        assert!(back.mute);
    }

    #[test]
    fn turn_vfo_off_needs_no_bookmark_and_has_only_its_start() {
        let mut e = ScheduleEditor::new_add(false, 0);
        e.vfos = vec![
            ("Master".into(), "Voice".into()),
            ("Ship".into(), "DSC".into()),
        ];
        e.vfo = "Ship".into();
        e.select_field(SchedEditorField::TurnOff);
        e.enter();
        assert_eq!(
            e.choice_label(SchedEditorField::TurnOff),
            "(•) Turn VFO off"
        );
        for f in [
            SchedEditorField::Bookmark,
            SchedEditorField::Center,
            SchedEditorField::CenterAt,
            SchedEditorField::CenterTools,
            SchedEditorField::End,
            SchedEditorField::Mute,
            SchedEditorField::Then,
        ] {
            assert!(!e.is_enabled(f), "{f:?}");
        }
        assert_eq!(e.vfo_options(), vec!["Master", "Ship"], "no (own)");
        e.start.set("0800");
        let j = e.build().unwrap();
        assert_eq!(j.action, JobAction::Off);
        assert_eq!((j.window.start, j.window.end), (800, 801));
        assert_eq!(
            (j.name(), j.kind_label(), j.vfo.as_str()),
            ("Turn off", "O", "Ship")
        );
        assert!(j.can_fire() && j.needs_multi_vfo());
        // edited again: it opens on the VFO row; Record needs a bookmark
        let mut e = ScheduleEditor::new_edit(0, &j, false, 0);
        assert_eq!(e.field(), SchedEditorField::Vfo);
        e.select_field(SchedEditorField::Record);
        e.enter();
        assert_eq!(e.build().unwrap_err(), "Choose a bookmark");
    }

    #[test]
    fn tune_only_has_no_end_no_outputs_and_no_mute() {
        let mut e = ScheduleEditor::new_add(false, 0);
        e.set_bookmark("Ships", &navtex()); // 2300-2330
        e.mute = true;
        e.select_field(SchedEditorField::TuneOnly);
        e.enter();
        for f in [
            SchedEditorField::End,
            SchedEditorField::Mute,
            SchedEditorField::RecNative,
            SchedEditorField::RecBaseband,
        ] {
            assert!(!e.is_enabled(f), "{f:?}");
        }
        // Navigation skips the disabled fields; a click does nothing.
        e.select_field(SchedEditorField::Start);
        e.down();
        assert_eq!(e.field(), SchedEditorField::Days, "End skipped");
        e.select_field(SchedEditorField::Record);
        e.down();
        assert_eq!(
            e.field(),
            SchedEditorField::Buttons,
            "outputs and Mute skipped"
        );
        e.up();
        assert_eq!(e.field(), SchedEditorField::Record);
        e.select_field(SchedEditorField::End);
        assert_eq!(e.field(), SchedEditorField::Record, "not selectable");
        // Start == End and an invalid End are fine: End is not used.
        e.end.set("");
        let j = e.build().unwrap();
        assert_eq!(j.action, JobAction::Tune);
        assert_eq!(j.window.start, 2300);
        assert_eq!(j.window.end, 2301, "stored as its start minute");
        assert!(!j.mute, "nothing to mute");
        // Back to recording: End is required again.
        e.select_field(SchedEditorField::Record);
        e.enter();
        assert!(e.is_enabled(SchedEditorField::End));
        assert!(e.build().unwrap_err().starts_with("End must be"));
    }

    #[test]
    fn tune_only_in_local_time_keeps_its_start() {
        let job = Job {
            action: JobAction::Tune,
            bookmark: BookmarkRef {
                list: "Ships".into(),
                name: "NAVTEX".into(),
            },
            window: Window::new(2330, 2331, [true; 7]),
            ..Job::default()
        };
        let e = ScheduleEditor::new_edit(0, &job, true, 60);
        assert_eq!(e.start.text(), "0030");
        let back = e.build().unwrap();
        assert_eq!((back.window.start, back.window.end), (2330, 2331));
        assert_eq!(back.window.days, job.window.days);
    }

    #[test]
    fn edit_keeps_the_jobs_switch_and_esc_reverts_then_cancels() {
        let job = Job {
            enabled: false,
            bookmark: BookmarkRef {
                list: "Ships".into(),
                name: "NAVTEX".into(),
            },
            window: Window::new(600, 630, [true; 7]),
            ..Job::default()
        };
        let mut e = ScheduleEditor::new_edit(0, &job, false, 0);
        assert!(!e.build().unwrap().enabled, "an Off job stays off");
        e.select_field(SchedEditorField::Start);
        type_str(&mut e, "07");
        assert_eq!(e.escape(), SchedEditorOutcome::Open);
        assert_eq!(e.start.text(), "0600", "reverted");
        assert_eq!(e.escape(), SchedEditorOutcome::Cancel);
    }

    #[test]
    fn a_dsc_bookmark_locks_native_on() {
        let mut e = ScheduleEditor::new_add(false, 0);
        e.record_native = false;
        let mut b = crate::bookmarks::model::Bookmark {
            name: "DSC 8".into(),
            frequency_hz: 8_414_500,
            ..Default::default()
        };
        b.vfo_type = crate::vfo::types::DSC.into();
        e.set_bookmark("L", &b);
        assert!(e.native_locked() && e.record_native);
        e.activate(SchedEditorField::Record);
        e.activate(SchedEditorField::RecNative);
        assert!(e.record_native, "cannot be switched off");
        assert_eq!(
            e.choice_label(SchedEditorField::RecNative),
            "    [x] Native (always)"
        );
    }

    #[test]
    fn a_job_in_a_group_takes_its_times_and_leaving_fills_them() {
        let g = Group {
            id: 9,
            name: "Watch".into(),
            window: Window::new(800, 900, [true; 7]),
            has_end: true,
            repeat: Repeat::Once,
            after: After::PrevTune,
            ..Group::default()
        };
        let mut e = ScheduleEditor::new_add(false, 0);
        e.set_bookmark("General", &navtex());
        e.groups = vec![g.clone()];
        assert_eq!(e.group_options(), vec![None, Some(9)]);
        e.select_field(SchedEditorField::Group);
        e.horizontal(1);
        assert_eq!(e.group, Some(9));
        assert_eq!(e.choice_label(SchedEditorField::Group), "◂ Watch ▸");
        assert_eq!(e.enter(), SchedEditorOutcome::PickGroup);
        for f in [
            SchedEditorField::Start,
            SchedEditorField::End,
            SchedEditorField::Days,
            SchedEditorField::Repeat,
            SchedEditorField::Then,
        ] {
            assert!(!e.is_enabled(f), "{f:?} is the group's");
        }
        assert_eq!(
            e.group_note(SchedEditorField::Start).as_deref(),
            Some("0800 (the group's)")
        );
        e.down();
        assert_eq!(
            e.field(),
            SchedEditorField::TuneOnly,
            "the group's rows skipped"
        );
        let j = e.build().unwrap();
        assert_eq!(
            (j.group, j.window, j.repeat),
            (Some(9), g.window, Repeat::Once)
        );
        assert_eq!(j.after, After::None, "its Then is the group's");
        // A group without an end takes no Record job.
        e.groups[0].has_end = false;
        assert_eq!(
            e.build().unwrap_err(),
            "Group \"Watch\" has no End: a Record job needs one"
        );
        e.activate(SchedEditorField::TuneOnly);
        assert!(e.build().is_ok(), "a Tune only job is fine");
        e.activate(SchedEditorField::Record);
        e.groups[0].has_end = true;
        // Out of the group: the form takes its times, repeat and Then.
        e.set_group(None);
        assert_eq!((e.start.text(), e.end.text()), ("0800", "0900"));
        let j = e.build().unwrap();
        assert_eq!(
            (j.group, j.repeat, j.after),
            (None, Repeat::Once, After::PrevTune)
        );
        // An edited job in a group opens in it.
        let mut in_g = j.clone();
        g.mirror(&mut in_g);
        let mut e2 = ScheduleEditor::new_edit(0, &in_g, false, 0);
        e2.groups = vec![g];
        assert_eq!(e2.group, Some(9));
        assert_eq!(e2.build().unwrap().group, Some(9));
    }
}
